# Providers

Model services NodeCraft talks to, how to set them up, and what they can do. Each provider is a
module in `crates/providers` behind a Cargo feature (CONTRIBUTING.md, "Adding a model or
provider"). API keys live in the OS keychain (#80), never in project files or logs.

| Provider | Feature | Auth | Modes | Notes and limits |
|---|---|---|---|---|
| **Deepgram** | `deepgram` | API key (`Authorization: Token`), keychain account `deepgram` | English audio file → text | Nova-3, smart formatting, unknown usage cost, no uncertain replay. See below. |
| **Black Forest Labs** | `bfl` | BFL API key in account `bfl` (`x-key`) | FLUX.2 klein 4B and 9B, pro, max and flex text → PNG; FLUX.1 Kontext pro and max image editing → PNG (#1060) | Direct queued generation with resumable cluster polling, bounded downloads and a quote by output megapixels (#1062); no automatic ambiguous submit replay or remote cancellation. See below. |
| **OpenAI** (Chat Completions) | `llm` | API key (`Authorization: Bearer`) | text → text, image + text → text, streaming | No idempotency keys on chat: a retried prompt may be billed again. Builtin catalog (`assets/catalog/openai.toml`, #503): GPT-6.1 Sol, GPT-6 Luna, GPT-4.1 mini, text → text and up to 16 images + text → text (#592), quoted at the output price on `max_tokens` (input billed on top; GPT-6.1 Sol and GPT-6 Luna at their 1.5x rate for prompts over 272K tokens, so the quote stays an upper bound); only GPT-4.1 mini offers `temperature`. |
| **OpenAI Audio** | `openai-audio` | existing `openai` API key (`Authorization: Bearer`) | text → WAV (Realtime API) or MP3, audio file → text | No automatic paid replay. The MP3 speech model shuts down January 6, 2027; the Realtime model replaces it. See below. |
| **Hugging Face Inference Providers** | `huggingface` | HF token with Inference Providers permission, keychain account `huggingface` | text → text, streaming | GPT OSS 120B through the explicit Groq route; direct router with the existing chat client, unknown usage price, no ambiguous replay. See below. |
| **OpenAI Images** | `openai-images` | supplied OpenAI API key (`Authorization: Bearer`) | generate, ordered references/edit, first-image alpha-mask inpaint, sizes/quality/transparency/N | Two dated GPT Image 2.5 models; usage price unknown; no ambiguous automatic submit replay, remote cancellation or builtin browser transport. See below. |
| **Gemini Images** | `gemini-images` | supplied Gemini API key (`x-goog-api-key`) | generation and ordered reference editing | Three stable Gemini models, unknown usage price; bounded inline JPEG outputs. |
| **Gemini Video** | `gemini-video` | supplied Gemini API key (`x-goog-api-key`), same `gemini` account | Omni Flash text, first/last frame and reference images → video with sound | Veo on the Gemini API is shut down; Veo now runs on Google Cloud (`google-veo`). Paid tier only; charged by measured tokens, no price before the run. See below. |
| **Veo on Google Cloud** | `google-veo` | a service-account key file, kept compact in the `google-cloud` account; a signed JWT is exchanged for an hour's OAuth token (`Authorization: Bearer`) | Veo 3.1, Fast and Lite: text → video with sound. Veo 3.1 and Fast also: first/last frame, and up to three subject references | Runs in the account's own project in `us-central1`. Quoted per second by resolution before the run. Never replayed after an ambiguous submit; no remote cancellation. See below. |
| **Google TTS** | `google-tts` | the same `google-cloud` service-account key as Veo (`Authorization: Bearer`, billed to the account's project) | text → speech (MP3): Chirp 3 HD, Neural2, WaveNet, Standard and Studio voices with speaking rate, pitch and SSML; Gemini 2.5 Pro, Flash, Flash-Lite and 3.1 Flash voices with a style prompt and two-speaker dialogue | One synchronous request per line. Classic voices are priced per character, and the cost is counted from the characters sent once the run is done; Gemini voices are billed by tokens Google doesn't report, so no price before the run. Never replayed; nothing to cancel. See below. |
| **Gemini images on Google Cloud** | `google-gemini-images` | the same `google-cloud` service-account key as Veo (`Authorization: Bearer`, billed to the account's project) | Gemini 3.1 Flash Image, 3 Pro Image, Nano Banana 2.1, 3.1 Flash-Lite Image and 2.5 Flash Image: text → image and up to 14 reference images (3 on 2.5) → image, with aspect ratio and 1K/2K/4K size | One synchronous `generateContent` request on the global endpoint. Quoted per image by size before the run; charged by the tokens the reply measured. Never replayed; nothing to cancel. See below. |
| **Gemini chat on Google Cloud** (Vertex AI `generateContent`) | `google-gemini-llm` | the same `google-cloud` service-account key as Veo (`Authorization: Bearer`, billed to the account's project) | Gemini 3.8 Flash: text and up to 16 PNG/JPEG/WebP images + text → text; through `LlmClient`, also PDFs, tools and streaming | rig-core's Gemini wire over our own transport (#1151); `global` endpoint unless `[providers] google_cloud_location` names a region. Thought signatures go back on their parts. Usage pricing, no up-front quote. No express-mode API keys. See below. |
| **Replicate** | `replicate` | supplied bearer token | pinned SDXL generation, img2img, mask inpaint; pinned scalar text | Versioned resumable predictions, bounded credential-free delivery downloads; unknown usage price. See below. |
| **Ollama** | `llm` | none (local, `http://127.0.0.1:11434`) | text, vision models, streaming | OpenAI-compatible `/v1`; models listed from `/v1/models`. Pull a model first. |
| **LM Studio** | `llm` | none (local, `http://127.0.0.1:1234`) | text, vision models, streaming | OpenAI-compatible server. |
| **vLLM / other gateways** | `llm` | optional bearer key | text, streaming | Any OpenAI-compatible base URL (`Endpoint::openai_compatible`). |
| **OpenRouter** | `llm` | API key | text, vision, streaming | Model ids like `anthropic/claude-opus-5-5`. |
| **LiteLLM** | `llm` | virtual key (bearer) | as configured on the proxy | Spend per request from `x-litellm-response-cost` (reaches budgets as the job's `Usage::cost`); a key's total spend and budget from `/key/info` (`LlmClient::litellm_key_info`); models from `/v1/models`. |
| **Azure OpenAI** (v1 Chat Completions) | `llm` | resource API key (`Authorization: Bearer`) | text chat and streaming | Reuses `LlmClient` through `Endpoint::azure_openai`; the **Azure OpenAI deployment** card sends the configured deployment name as `model`. Unknown usage price requires explicit acceptance. No dated `api-version` or Azure SDK. |
| **Amazon Bedrock** (OpenAI-compatible Chat Completions on `bedrock-runtime`) | `llm` | Bedrock API key (`Authorization: Bearer`), keychain account `bedrock`; or AWS access keys signed with SigV4 (`bedrock:aws-*` accounts, #1163) | OpenAI route: text → text, streaming. Converse: text, images (≤ 3.75 MB each) and PDFs (≤ 4.5 MB each) + text → text, tools, reasoning kept across turns, streaming | Reuses `LlmClient` through `Endpoint::bedrock` with `[providers] bedrock_region`. GPT OSS 120B and 20B cards; unknown usage price requires explicit acceptance; no automatic paid replay. Native Converse (`Endpoint::bedrock_converse`, #1150) for whole and streamed chat, with no card yet; its live smoke test has not been run. SigV4 from stored AWS access keys on both routes (#1163); no AWS SDK or AWS credential discovery. See below. |
| **Anthropic** (Messages) | `llm` | API key (`x-api-key`, `anthropic-version: 2023-06-01`) | text, image + text → text, streaming | Default model `claude-opus-5-5`. Builtin catalog (`assets/catalog/anthropic.toml`, #503): Opus, Sonnet and Haiku 5.5, text → text and up to 16 images + text → text (#592), quoted at the output price on `max_tokens` (input, images included, billed on top). Each image may be at most 7.5 MB (10 MB once base64-encoded); a larger one is refused before sending. Current models reject sampling parameters, so `temperature` is only sent when set; thinking is adaptive and not configured. A `refusal` stop is reported as blocked content. |
| **DeepSeek** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `deepseek` | text → text, tools, streaming | rig's DeepSeek dialect (#1122): a reply's `reasoning_content` is kept and sent back with later turns, as its thinking models want when a request carries tools. Catalog `assets/catalog/deepseek.toml`: `deepseek-flash` and `deepseek-v4-pro`, quoted at the **peak** output rate on `max_tokens` (off-peak hours cost half; input billed on top). |
| **Mistral** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `mistral` | text → text, tools, streaming | rig's Mistral dialect (#1122), its own content chunks. Catalog `assets/catalog/mistral.toml`: `mistral-large-4` and `mistral-small-2603`, text only for now, quoted at the output rate on `max_tokens` (prices from each model's docs page; mistral.ai/pricing draws its table in the browser). |
| **Groq** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `groq` | text → text, tools, streaming | rig's Groq dialect (#1122). Catalog `assets/catalog/groq.toml`: `openai/gpt-oss-120b` and `openai/gpt-oss-20b`, usage pricing with no up-front quote (they reason, and Groq's docs don't say `max_tokens` caps reasoning), settled at the per-token rates. |
| **xAI** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `xai` | text → text, tools, streaming | rig's xAI dialect on its Chat Completions route (#1122; xAI calls it legacy, the Responses API is not used). Catalog `assets/catalog/xai.toml`: `grok-4.7` and `grok-4.3`, usage pricing with no up-front quote (xAI's docs don't say `max_tokens` caps reasoning), settled at the per-token rates. xAI counts reasoning apart from `completion_tokens`; settlement counts it as reply tokens (as every OpenAI-dialect endpoint does: the larger of `completion_tokens` and `total_tokens` less `prompt_tokens`). |
| **Together AI** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `together` | text → text, tools, streaming | rig's Together dialect (#1152). Catalog `assets/catalog/together.toml`: `zai-org/GLM-5.3` and `deepseek-ai/DeepSeek-V4.1-Flash`, quoted at the output rate on `max_tokens` (Together's reasoning guide says it caps reasoning and answer together; input billed on top). Reasoning isn't kept between turns: Together serves many models and names the field per model. |
| **Moonshot** (Kimi, Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `moonshot` | text → text, tools, streaming | rig's Moonshot dialect (#1152), sending each earlier turn's `reasoning_content` back, as K3 and K3.1 Pro require. Base URL `https://api.moonshot.ai/v1`. Catalog `assets/catalog/moonshot.toml`: `kimi-k3.1-pro` and `kimi-k3`, quoted at the output rate on `max_tokens`, which caps reasoning and answer together (16,000 by default, as Kimi advises). |
| **Z.AI** (GLM, Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `zai` | text → text, tools, streaming | rig's Z.AI dialect (#1152), sending earlier turns' `reasoning_content` back, as Z.AI asks with tools. Base URL `https://api.z.ai/api/paas/v4`. Catalog `assets/catalog/zai.toml`: `glm-5.3` and `glm-5.3-flash`, usage pricing with no up-front quote (they always think, and Z.AI's docs don't say `max_tokens` caps reasoning), settled at the per-token rates. |
| **MiniMax** (text, Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `minimax` | text → text, tools, streaming | rig's MiniMax dialect (#1152), sending earlier turns' `reasoning_content` back, as MiniMax asks for multi-turn tool calls. Base URL `https://api.minimax.io/v1`. Catalog `assets/catalog/minimax-llm.toml`: `MiniMax-M4` and `MiniMax-M3.1-Flash`, quoted at the output rate on `max_tokens` (its API reference says thinking counts toward it). MiniMax's video, speech and music models still run through fal. |
| **Perplexity** (Sonar Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `perplexity` | text → text, streaming; **no tools, images or PDFs** | rig's Perplexity dialect (#1152). A request with tools, tool turns, images or PDFs is refused before it is sent. Catalog `assets/catalog/perplexity.toml`: `sonar` and `sonar-pro` at an **unknown price** (Perplexity no longer publishes Sonar's rates, and searches cost per request), so runs need an explicit unpriced-jobs allowance. Perplexity says Sonar Chat Completions support ended on 2026-09-27 and is moving Sonar to its Agent API model by model; requests still work until a model is moved. |
| **Hyperbolic** (Chat Completions) | `llm` | API key (`Authorization: Bearer`), keychain account `hyperbolic` | text → text, streaming; **no tools, images or PDFs** | rig's Hyperbolic dialect (#1152), at Hyperbolic's current base URL `https://api.hyperbolic.ai/inference/v1`. Tools, tool turns, images and PDFs are refused before sending. Catalog `assets/catalog/hyperbolic.toml`: `glm-5.3` and `deepseek-v4.1-flash`, quoted at the output rate on `max_tokens` (thinking counts against it, per its docs). |
| **Mira** (inference service) | `llm` | API key (`Authorization: Bearer`), keychain account `mira` | text → text, streaming; **no tools, images or PDFs** | rig's Mira dialect (#1152), at `https://console.mira.network/inference/v1` (Mira's API reference; rig's default host isn't in its docs). The dialect flattens every message to a string and takes no tools, so tools, tool turns, images and PDFs are refused before sending. Catalog `assets/catalog/mira.toml`: `openai/gpt-4o-mini` and `anthropic/claude-sonnet-4-5` (the reference's examples) at an **unknown price** (no published rates); streamed replies report no usage. |
| **Cohere** (native chat, `/v2/chat`) | `llm` | API key (`Authorization: Bearer`), keychain account `cohere` | text → text, tools, streaming | `Dialect::Cohere` on rig's Cohere chat wire (#1152), not Cohere's OpenAI Compatibility API: only the native reply states `usage.billed_units`, what Cohere charges, and replies settle on it (the `tokens` count includes Cohere's own template). Strict tools map to Cohere's single `strict_tools` flag, sent only when every tool asks for it. Tool plans and thinking aren't kept. Images and PDFs are refused for now. Catalog `assets/catalog/cohere.toml`: `command-a-plus-05-2026` (unknown price: Cohere's pricing page states no per-token API rate for it, so runs need an unpriced-jobs allowance) and `command-r-08-2024` (quoted at the output rate on `max_tokens`). |
| **ComfyUI** | `comfyui` | none locally; optional auth header for servers behind a proxy | whatever the workflow does (image, video, audio, 3D) | The catalog's FLUX.1 [dev] and SDXL cards run a built-in workflow of core nodes (text-to-image at the card's aspect ratio, or image-to-image from an image scaled to about one megapixel, keeping its shape) with the checkpoint chosen on the card; a checkpoint the server doesn't list is named before anything is uploaded. After the server is read, the model picker's ComfyUI group also lists the server's own models by type (`comfy.models.list`, #970). Only Generate image cards get them. A listed checkpoint runs through the FLUX graph when a word in its name starts with `flux`, and through the SDXL graph otherwise. SD 1.x/2.x names and names whose architecture isn't recognised carry a warning that they may fail. Names that hint at video, audio, SD3, inpainting, refiners, FLUX tool models or other model families are shown as unavailable. LoRAs, VAEs, text encoders, diffusion models and upscalers are listed as unavailable, each with its reason, because no built-in workflow loads them on their own. The picker hides unavailable entries, with their count, until **All** (or **Show why** below the list) shows them. Imported workflow cards are listed by title, and choosing one places a copy. A name the server doesn't list is refused, never replaced (docs/decisions/2026-11-03-comfy-server-models-in-picker.md). A ComfyUI workflow card (#9, model `comfyui.workflow`, free) carries the workflow imported onto it as a `comfy.workflow` text input and its parameter values as a `comfy.values` text input (a JSON object of `<node>.<input>` to a string, number or boolean); a `comfy.outputs` text input names the output nodes it keeps, and the workflow's other output nodes are dropped before queueing; all three are bounded at 1 MiB and checked, with the workflow, before anything is uploaded. `comfy.workflow.import` places a workflow file (API or UI format) as such a card, read against the server's node list that `comfy.nodes.refresh` (palette: Read ComfyUI server nodes) fetches; dropping the file or pasting its JSON on the canvas does the same. Pasted workflow text is titled Pasted workflow because the text clipboard supplies no filename; a file drop keeps its filename. Several servers can be set up at once (#864): each has a name, an address and an optional cap on how many jobs it takes at once, and one is the default. A ComfyUI card runs on the default unless `comfy.server.use` (the card menu's **ComfyUI server**) names another; a card naming a removed server follows the default. Each server is its own provider instance with its own scheduler lane, so two cards on one canvas run on two machines, and a job restored after a restart goes back to the server it was sent to. In the desktop app the toolbar's **ComfyUI** panel adds, edits, removes and checks servers and picks the default: a check (`comfy.nodes.refresh {server}`) reads a server's nodes and reports its ComfyUI version, first device with free VRAM, and queue (`/system_stats`, `/queue`). Only the default's node list is kept for importing workflows. Changing or removing a server drops only that server's adapter and what was read from it. Other jobs carry an API workflow, `<node>.<input>` value overrides and media inputs (uploaded under content-hash names with the extension the loader lists, e.g. `.mov`, `.mkv`, `.mp3`; a file a loader can't read, such as a sound for `LoadImage`, is refused before anything is uploaded). Video and audio loaders and savers map to Video and Audio, including the video helper suite's `VHS_LoadVideo`, whose upload `/object_info` doesn't flag (#110). Missing custom nodes and models are reported before queueing. Prompt ids are salted per install; retries never queue twice. Only `output` files are results (previews aren't kept), up to 256 MiB per run, the most a run keeps. The returned bytes are sniffed, so an animated WebP lands on an image port. Polling reports queue position and completion; on the desktop and CLI the server's WebSocket (`ws://`, or `wss://` for an `https://` address, opened before each prompt is queued and reopened if lost) adds how far a running prompt is and which node runs, and the desktop app shows the sampler's preview pictures ([below](#comfyui-preview-pictures)). The browser, a certificate this computer doesn't trust, or a proxy that refuses upgrades falls back to polling ([HTTPS servers](#comfyui-progress-over-https)), and a run resumed after a restart shows no fraction until it ends. Servers too old for prompt-scoped `/interrupt` stop whatever runs when you cancel. |
| **fal.ai** | `fal` | host-supplied key (`Authorization: Key`) | FLUX image/styles, Ideogram image, Wan, Luma Ray and LTX video, Luma Photon image, Kokoro audio, Trellis 3D, ESRGAN upscale, Bria background removal | Explicit live aliases; queue polling/resume, bounded whole-output downloads and best-effort cancellation. Dated estimates for Ideogram, Trellis, style training, image-only Bria and Ray; FLUX, Wan and Kokoro quote the most a run can cost, ESRGAN stays by usage. |
| **Magnific** | `magnific` | separate `magnific` key (`x-magnific-api-key`) | one image → Precision V2 photo enhancement, 2× or 4× | Native streamed project storage required. Credit-based monetary cost stays unknown and requires consent. Saved task polling, no ambiguous submit replay or remote cancellation; delivery links expire after 30 minutes. See below. |
| **HeyGen through fal** | `fal` | the existing fal key | supplied speech and one photo → Photo Avatar4, or MP4 → Speed/Precision lip sync | Native streamed storage required. Unknown monetary price with explicit consent; supplied PCM WAV, no TTS/stock voices. See below. |
| **Pika 2.5 through fal** | `fal` | the existing fal key | prompt and one first frame → 720p video, 5/10 seconds; prompt and 2–5 keyframes → 720p video, 5–25 seconds | Native streamed project storage required; $0.05 a second. No text-to-video (removed by fal); see below. |
| **Topaz Precision through fal** | `fal` | the existing fal key | one upright image → Standard V2 upscale PNG | Native streamed project storage required; integer 1–4× within one $0.08 output block. Existing queue/resume and no ambiguous paid replay; see below. |
| **Seedream 4.5 (BytePlus ModelArk)** | `seedream` | API key (`Authorization: Bearer`) | text → one image; ordered multi-reference editing | Dated `seedream-4-5-251128`; one JPEG, 2K/4K, up to 14 references. No automatic paid replay or remote cancellation; no builtin browser no-redirect transport. |
| **Seedance 2.5 and 2.0 (BytePlus ModelArk)** | `seedance` | the Seedream key (`Authorization: Bearer`) | text, a first (and last) frame or reference images → video with sound | 2.5, 2.0, 2.0 Fast and 2.0 Mini, dated; 4–30 s (2.5) or 4–15 s, 480p to 1080p (4K on 2.0). Quoted per second at an upper bound; billed only when a video succeeds. Cancel while queued; no automatic paid replay. See below. |
| **Tripo** | `tripo` | API key (`Authorization: Bearer`) | text → 3D, image → 3D, multiview (front/left/back/right) → 3D | One textured PBR GLB per task on a Generate 3D card; five model versions, each with its dated per-task estimate. No remote cancellation and no automatic paid replay. See below. |
| **Meshy** | `meshy` | API key (`Authorization: Bearer`) | text → 3D, image → 3D, multi-image → 3D, retexture and remesh a wired GLB | One GLB per task on a Generate 3D card; dated per-task estimates. Tasks can't be cancelled. No automatic paid replay. See below. |
| **Higgsfield** | `higgsfield` | key id and secret, stored as `id:secret` (`Authorization: Key`) | SOUL 2 text, or text and one scene image, → 1 or 4 images, optionally with an account Soul ID; Kling 2.5 Turbo Pro image → video; Genjutsu motion transfer and object swap (video + images → video); Soul ID training (images → identity) | Credits priced by plan, so SOUL and Kling prices are unknown; the adapter can ask Higgsfield for an estimate. Genjutsu is quoted per second of source at list price, an upper bound. Idempotent submits, replayed after a lost reply; cancel while queued. See below. |
| **Runway** | `runway` (feature `runway`) | API key (`Authorization: Bearer`, keychain account `runway`) | Gen-4.5 text or first frame → video; Gen-4 Turbo first frame → video | Standard MP4, 2–10 seconds. 0.12/0.05 USD per second before tax. No submission deduplication; uncertain creates are never replayed. See below. |
| **Kling** | `kling` (feature `kling`) | API key (`Authorization: Bearer`), or access key and secret key stored as `ak:sk`, which sign a 30-minute HS256 token per request | Kling 2.5 Turbo, 2.1 Master and 1.6 text → video and start frame (+ end frame) → video; Kling 1.6 up to four references → video; Kling Image 2.1 text → image | Kling 2.5 Turbo and Kling Image 2.1 quote the most a run can cost; no price is published for the others any more. One create per job carrying an `external_task_id` from the idempotency key; never replayed automatically; no remote cancellation. See below. |
| **Comfy Cloud** | `comfy-cloud` (feature `comfy-cloud`) | Comfy API key (`Authorization: Bearer` on v2, `X-API-Key` on `/api/object_info`) | whatever the workflow does, on Comfy-hosted GPUs | The same job shape as ComfyUI. Inputs upload as assets; one idempotency key per run, never charged twice; no automatic paid replay. Partner (API) nodes are not supported. See below. |
| **Stability AI** | `stability` (feature `stability`) | Bearer API key, keychain account `stability` | Core text → image, Audio 3 Large text → audio, Fast 3D image → GLB | Direct first-party APIs; dated fixed-call estimates. Audio polls/resumes one accepted id; no submission deduplication or confirmed cancellation. Desktop/CLI only. See [details](#stability-ai-direct). |

## Retired APIs

**OpenAI Sora (#28):** as verified on October 24, 2026, OpenAI's Videos API and Sora 2 models
were shut down on September 24, 2026. The official
[deprecation notice](https://developers.openai.com/api/docs/deprecations#2026-03-24-sora-2-video-generation-models-and-videos-api)
lists no replacement. NodeCraft has no Sora adapter or catalog entry; this retired API is not
an available generation option. Other video adapters retain their own documented models,
credentials and pricing. Any future Sora integration needs a newly verified supported API.

## Image facts on inputs and outputs

An imported image's reference says whether it has an alpha channel, its stored bits per channel
and its colour-space tag, all verified against its bytes when the project is saved or opened
([decision](decisions/2026-10-21-image-header-metadata.md)). A field can be absent, which means
unknown, and outputs written by provider adapters record only their size for now. So an adapter
deciding an alpha or format policy probes the bytes it sends, as every adapter below already
does, and never treats an absent field as "opaque 8-bit sRGB".

## Setting up catalog providers

The engine builds an adapter for every provider the model catalog names
(`engine::provider_setup`, #409). Each paid adapter reads its key from the keychain account below;
ComfyUI and LiteLLM read their servers from `config.toml`, which their panels write on the desktop,
or the browser's per-site Providers panel (#721). An adapter that can't be built is reported with what
to do, and a node routed to it is refused before planning, so no request is sent.

The API keys panel shows how many models a key opens and, where the provider's documentation names one, a link to the page that
makes keys (`engine::provider_guide::key_page`; Mira, Azure OpenAI and LiteLLM have none). A run that lacked the key is asked
for again once it is saved. In the ComfyUI servers panel **Use the server on this computer** fills in `http://127.0.0.1:8188` and asks
it for its nodes; the answer tells a server that isn't running from something that isn't ComfyUI. ComfyUI's desktop app listens
at port 8000 instead.

| Catalog provider | Keychain account | Also needs |
|---|---|---|
| `openai` (chat) | `openai` | — |
| `anthropic` (chat) | `anthropic` | — |
| `deepseek` (chat) | `deepseek` | — |
| `mistral` (chat) | `mistral` | — |
| `groq` (chat) | `groq` | — |
| `xai` (chat) | `xai` | — |
| `together` (chat) | `together` | — |
| `moonshot` (chat) | `moonshot` | — |
| `zai` (chat) | `zai` | — |
| `minimax` (chat) | `minimax` | — |
| `perplexity` (chat) | `perplexity` | — |
| `hyperbolic` (chat) | `hyperbolic` | — |
| `mira` (chat) | `mira` | — |
| `cohere` (chat) | `cohere` | — |
| `azure-openai` (chat) | `azure-openai` | `[providers] azure_openai_url` with an HTTPS Azure resource root or its `/openai/v1` base |
| `bedrock` (chat) | `bedrock` (a Bedrock API key), or `bedrock:aws-access-key-id` + `bedrock:aws-secret-access-key` (+ optional `bedrock:aws-session-token`, `bedrock:aws-expiration`) for SigV4 | `[providers] bedrock_region` with an AWS Region code such as `us-east-1`, and access to the model in that Region |
| `openai-images` | `openai` | — |
| `replicate` | `replicate` | — |
| `seedream` | `seedream` | — |
| `seedance` | `seedream` (the same ModelArk key) | each Seedance model activated in the ModelArk console |
| `tripo` | `tripo` | — |
| `meshy` | `meshy` | — |
| `higgsfield` | `higgsfield` (the key id and secret joined as `id:secret`) | — |
| `kling` | `kling` (an API key, or the access key and secret key joined as `ak:sk`) | — |
| `elevenlabs` | `elevenlabs` | — |
| `google-veo` | `google-cloud` (paste the whole service-account key file; it is stored compactly) | the Vertex AI API enabled, and the Vertex AI User role on the account's project |
| `google-tts` | `google-cloud` (the same key as `google-veo`) | the Cloud Text-to-Speech API enabled in the account's project; Gemini voices also need the Vertex AI User role |
| `google-gemini-images` | `google-cloud` (the same key as `google-veo`) | the Vertex AI API enabled, and the Vertex AI User role on the account's project |
| `google-gemini-llm` (chat) | `google-cloud` (the same key as `google-veo`) | the Vertex AI API enabled, and the Vertex AI User role on the account's project; optional `[providers] google_cloud_location` (`global` when unset, and recommended; or a region that serves the model, such as `northamerica-northeast1`) |
| `comfy-cloud` | `comfy-cloud` | — |
| `comfyui` | `comfyui:<host>:<port>`, or `comfyui:<host>` when the address names no port (optional bearer token) | `[[providers.comfyui]]` entries with `name`, `url` (such as `"http://127.0.0.1:8188"`), optional `max_jobs` (1–16; unset, 4), optional `allow_insecure_token` ([below](#server-addresses-and-tokens)) and optional `send_comfy_key` ([below](#comfyui-partner-nodes)), and `[providers] comfyui_default` naming one (or the desktop toolbar's ComfyUI panel), and the per-install `install_salt`; an older `comfyui_url` is read as one server |

### Server addresses and tokens

Every server address a person sets passes the same check (`base_url::ServerUrl`), on the desktop,
in the CLI and in the browser: `http` or `https`, a host, and no user name, password, query or
fragment. A key or token goes out over HTTPS, or over plain HTTP only to this machine or a private
IP address (`127.0.0.1`, `192.168.1.5`, `localhost`). Any other host name counts as remote, even
one on your own network, because its address can change.

- **ComfyUI** works without a token, so any `http://` address may be used without one. With a
  token stored for it, such a server isn't used until the address is `https://`, the token is
  removed, or sending it is allowed for that server: **Send the token anyway** in the ComfyUI
  panel (desktop) or the Providers panel (browser), or `allow_insecure_token = true` in its
  `[[providers.comfyui]]` entry. Changing the address in a panel takes the permission back.
- **LiteLLM** is held to the same rule for its virtual key, with no permission to give.
- **Custom endpoints** always get a key, so a remote `http://` address is refused.

### Custom endpoints (base URLs)

Any provider with a key can be served from another server that speaks its API, such as vLLM,
LM Studio or a gateway in front of it (#960, #1271). A LiteLLM server has [its own entry](#litellm).
On the desktop and in the CLI, set the base URL under `[providers.base_urls]` in `config.toml`, by
catalog provider id. It takes the place of the provider's own, which the panel shows as its
default, version path included. Four take none, and the panel says why: Amazon Bedrock (its Region
decides the address, and requests are signed for it), Google Cloud (it signs in with the service
account's own addresses), Azure OpenAI (`azure_openai_url` is its address) and Comfy Cloud.
In the desktop app, choose a provider in the API keys panel and its **Endpoints** rows show the
address it uses (its default, or the one set); those that have one set are always listed. They set, change or reset it next to the key (#962): an address is
checked before anything is saved, written to `config.toml` at once, and runs and **Test** follow
it without a restart. The app reads a hand edit of the file when it starts, so restart it after
editing the file. In the browser, only OpenAI chat can take a base URL: use the Providers panel's
**Custom endpoints** field (`providers.settings_set {base_urls}`).

```toml
[providers.base_urls]
openai = "http://127.0.0.1:4000/v1"        # chat: /chat/completions
anthropic = "https://gateway.example/v1"   # chat: /messages
openai-images = "http://127.0.0.1:4000/v1" # /images/generations and /images/edits
replicate = "https://gateway.example/replicate" # in place of https://api.replicate.com/v1
```

- With no entry, or a blank one, the provider uses its own API, and nothing about it changes.
- **The key.** The provider's own keychain account holds the key (`openai` or `anthropic`); put
  the key the server expects there, such as a LiteLLM virtual key. Requests go to the configured
  host, and the key is dropped when a redirect leaves its origin. While any provider has a base
  URL, NodeCraft never sends that account's key to a provider's own API:
  - another adapter that reads the same account but has no base URL of its own is refused. With
    `openai` set, OpenAI Images (`openai-images`) and OpenAI speech and transcription
    (`openai-audio`) need their own entries. The same goes for the three Gemini providers, and for
    Seedream and Seedance;
  - a request that would take the key anywhere else is refused, such as a status address on another
    host in the server's reply. Files are fetched from where the server says, without the key, but
    an adapter that takes files only from its provider's own hosts still does. So a gateway has to
    pass the provider's own links on unchanged. If it puts its own in their place, a fal or Black
    Forest Labs job is refused after it was started, and files from those two, Replicate, Runway,
    Magnific and Gemini video can't be fetched. Elsewhere a link to a local address or with a port
    of its own can't be. Such jobs may already be billed;
  - no redirect is followed with the key (the text providers follow one that stays on the same
    server). A finished file's redirect to another host is followed, without the key;
  - OpenAI's Realtime speech connects below the same address, which must be HTTPS for it;
  - Black Forest Labs answers from regional servers, and a gateway isn't told which: it has to find
    a task whatever region took it;
  - `keys.test` checks the key at that server instead (#962): `GET <base>/models` with the key as
    `Authorization: Bearer` for `openai`, `GET <base>/models?limit=1` with `x-api-key` for
    `anthropic`, and for others the provider's own check, if it is below their default address;
    redirects not followed. If the settings disagree on one server for the account
    (OpenAI chat and OpenAI Images set to different ones, or the file now names another address,
    or none, than the app saved), it answers *unverifiable* and sends nothing;
  - the desktop agent panel follows the OpenAI or Anthropic base URL, or refuses. It also
    refuses until a restart if the file now names a different base URL than at startup.
- **The address.** A base URL must be HTTPS, or plain HTTP to a local address: loopback, a
  private (RFC 1918) or link-local IPv4 address, a link-local or unique local IPv6 address, or
  `localhost`. Carrier-grade NAT (`100.64.0.0/10`, which includes Tailscale's addresses) and
  tunnelled IPv6 forms need HTTPS. Other schemes, credentials, queries and fragments are refused
  with a message that never repeats the address.
- **No fallback.** If an entry is set but can't be used, the provider's adapter isn't built: its
  runs are refused, and nothing goes to the default host instead. That holds for an entry that
  isn't text, and for a key spelled like a provider's with other case or `_` (such as `OpenAI`);
  both are kept as written. Other unknown keys are kept and ignored. If the settings file, or
  its whole `[providers]` section, can't be read, NodeCraft reports it at startup and uses
  defaults, which brings back every provider's own API; fix it before running. In the browser, a damaged
  stored record refuses every custom endpoint until you save again.
- **The browser.** Its `fetch` follows redirects itself and drops only `Authorization` across
  origins, so Anthropic's `x-api-key` could follow a redirect to another host. OpenAI Images
  needs a no-redirect transport the browser doesn't have. Both are therefore desktop and CLI
  only.
- **Price.** Catalog models keep their id, the `provider_model` sent to the server, and their
  catalog price. A step that would be quoted free is quoted as unknown-price: a run with a
  budget cap is blocked, and an uncapped run needs the unknown-price consent. The quote binds
  the base URL, so changing it means quoting again. A finished job is charged at least its
  estimate: the server's reported tokens can raise the charge, never lower it, and its
  `x-litellm-response-cost` header isn't read.
- **Retries.** A custom server is assumed to ignore idempotency keys, so a lost or failed
  request is never sent again automatically. The job keeps its charge, unresolved, for
  reconciliation.
- **Model names.** The server must know the catalog's model names (`provider_model`, such as
  `gpt-4.1-mini-2025-04-14`). For LiteLLM, add them as model aliases.

The rules are recorded in
[the custom base URL decision](decisions/2026-11-03-custom-base-urls.md) and
[its extension to every provider](decisions/2026-12-25-endpoints-for-every-provider.md). Models that only the
server offers can be used through [LiteLLM](#litellm).

### Several keys for one provider

A provider can have keys beside its main one (#1272), each with a name and, if it needs one, its own
address. In the API keys panel choose the provider, enter a **Key name** (lowercase letters, digits,
`-` and `_`), its **Key address** if it isn't for the provider's own API, and the key. The key is kept in
the keychain as `<provider>:key:<name>`; the name and address are settings:

```toml
[[providers.keys]]
provider = "openai"
name = "studio"
url = "https://gateway.example.com/v1"   # optional
```

A card runs on the main key unless its menu's **API key** (`provider.key.use`) names another. A card
whose key isn't on this computer is refused; it never runs on another account's key. A named key
goes to its own address or, without one, to the provider's own API, also when the main key has a custom
address. LiteLLM and Azure OpenAI have no API of their own, so there a blank address is the main key's.
Each key's jobs run beside the others' and are followed with it after a restart. **Test** checks a key
at its own address. Removing a key removes its entry.

Amazon Bedrock, Comfy Cloud, OpenRouter and ComfyUI servers don't take named keys. Voices and other
lists a provider gives are read with the main key; [LiteLLM](#litellm)'s models are read with every key.

### LiteLLM

A LiteLLM server has its own address and key, beside OpenAI's, which stay as they are (#1270). In the
API keys panel choose **LiteLLM** as the provider, enter the **Server address** (with or without
`/v1`) and, if the server needs one, its key, and save. NodeCraft reads which models the server
offers then, at every start, and whenever the address or key changes; **Refresh models** reads them
again. The address is `[providers] litellm_url` in `config.toml`; the key is the `litellm` keychain
account. The address follows the rules above, except that a server used without a key may be at any
`http://` address. A new address saved together with a key is used once the keychain has the key; until
then none is set, and if the key can't be saved the address before comes back. An address changed on
its own takes the stored key along, which the panel says.

- **What is read.** `GET /v1/models` for the names the key may use, then `GET /model/info` and, where
  the key may not read that or it leaves a kind out, `GET /model_group/info` for what each model
  makes. None of these cost anything. Redirects aren't followed.
- **Several keys.** Named LiteLLM keys are read too, each with its own key at its own address (#1282). A
  main server isn't needed. A model that several keys offer is shown once; if their servers disagree on
  what it is, the main one counts, then the first in settings, and a key whose server means something else
  by the name doesn't offer it. A server that is slow or fails hides no other's models, and what was read
  from it before stays until it is removed or its address changes. The panel says for each key what was
  read, or why not.
- **Which key a card gets.** Giving a card a model that its key doesn't offer also gives it a key that does,
  in the same undo step: the main one if it can, else the first in settings. A key you chose that offers
  the model stays. Nothing is chosen when a card runs: one whose key doesn't offer its model, as in a
  project from before, is refused before anything is sent, with the keys to choose from. A Technique
  carries no key, so its cards run on the main one; to run one on a named key's server, make that server
  the main one or detach the Technique.
- **Where models appear.** Chat, completion and responses models on text cards, image generation models
  on image cards, each named as on the server (`litellm.<name>` in projects). Embeddings, speech,
  transcription, video and other kinds have no card that runs them through LiteLLM; the panel says how
  many were left out. When the server doesn't say what a model makes, NodeCraft goes by its name
  (`flux`, `dall-e`, `gpt-image` and the like are images, the rest text), and the panel and the
  model's description say so. Set `model_info.mode` on the server to correct one.
- **Runs** go to the LiteLLM server with its key: `/v1/chat/completions` and `/v1/images/generations`.
  Image cards send a prompt; editing with reference images isn't supported through LiteLLM yet. An image
  the server gives as a link is downloaded at once, without the key or redirects; a link into this
  machine or a private network is followed only from a server there, or to the server itself. If some of several images can't be downloaded,
  the card gets the others.
- **List price.** Where `/model/info` gives a price, the model picker, the card and the CLI show it as the
  server's list price, never as a quote (#1284): `input_cost_per_token` and `output_cost_per_token` for text
  models, `output_cost_per_image` (also by size, as `output_cost_per_image_2K`), `output_cost_per_image_token`,
  `input_cost_per_image_token` and `input_cost_per_token` for image models. LiteLLM lists some image models with
  only `input_cost_per_image`, which there is the price of an image made, also with an `input_cost_per_pixel` beside it. Prices per pixel aren't shown: they
  say nothing without a size. Amounts are to the nearest millionth of a dollar. A price of `0` is left out, not shown as free, as LiteLLM also lists it where
  nobody entered one; so is anything that isn't a sensible number. Each key's server has its own prices, and a card shows that
  of the key it runs on. Set `model_info` on the server to add or correct a price.
- **Price.** Unknown before a run, whatever the server lists: a run with a budget cap is blocked, and
  one without needs the unknown-price consent. The card says what its last run with this model and key cost, where the server reported it, and leaves out one that still goes on. The job is charged what the server's
  `x-litellm-response-cost` header reports; a reported `0` counts as no report. A request that may
  have been sent is never sent again by itself.
- **When it can't be read**, the panel says why (the server can't be reached, it refused the key, or
  the reply is no model list), and the models read before stay for the session. The models of an
  address that was changed or removed go. Cards keep their model's name either way.
- **CLI.** A command whose project names a `litellm.` model reads the lists of all LiteLLM keys first. `serve` doesn't.
- **Browser.** The address can be saved in the Providers panel, but the models aren't offered yet.

Select **Azure OpenAI deployment** on a text generation card and enter your exact Azure
deployment name in **Azure deployment name**. NodeCraft accepts 1–64 ASCII letters, digits,
hyphens, underscores or dots and sends that value unchanged as `model`; the name need not
match the underlying model. Blank or malformed names refuse before any request. The card
offers text input/output and an output-token cap; the selected deployment must support v1
Chat Completions. Its generic quality/latency values are discovery hints only.

No universal Azure price is assumed. The catalog uses `ByUsage`, so the picker says
**Usage based (USD)** and run confirmation requires explicit unknown-price acceptance.
Azure returns token usage, not a monetary charge: this card cannot settle an exact dollar
cost. An unknown-price acceptance is not a monetary ceiling. Custom hosts with a validated
catalog can instead use actual rates and a literal deployment name as `provider_model`.
NodeCraft does not load arbitrary catalog files at runtime. The browser has no Azure endpoint
settings panel; native desktop/CLI configuration is supported below.

For native desktop/CLI use, save the resource key through `keys.set` with account
`azure-openai` (or the API keys panel), and set the non-secret endpoint in settings:

```toml
[providers]
azure_openai_url = "https://YOUR-RESOURCE.openai.azure.com"
```

The preset also accepts `https://YOUR-RESOURCE.services.ai.azure.com/openai/v1/`. It refuses
HTTP, embedded credentials, queries, fragments and legacy `/openai/deployments/...` paths.
It sends the shared Chat Completions request to `/openai/v1/chat/completions`, with the
output cap as `max_completion_tokens` (including reasoning tokens); omit `temperature` for
deployments that reject it. API-key authentication is supported; Entra login/token refresh,
Responses API, model discovery as deployment discovery and dated preview endpoints are not.
This follows Microsoft's [v1 migration guide](https://learn.microsoft.com/en-us/azure/foundry/openai/api-version-lifecycle?tabs=key)
and [Chat Completions reference](https://learn.microsoft.com/en-us/rest/api/microsoft-foundry/azureopenai/chat),
checked 2026-10-24.

Chat completes at submit; polling has no remote job and cancellation cannot undo an accepted
request. Streaming text, token usage, bounded replies and error mapping reuse the shared
adapter. No idempotency guarantee is advertised: Azure disables automatic retries of an
uncertain submission, since manually retrying can cost again. Offline contract tests cover endpoint construction, deployment names,
auth secrecy, usage, streaming, content filtering, errors and the synchronous lifecycle.
The opt-in smoke test costs tokens and was not run for this addition:

```sh
NODECRAFT_LIVE_AZURE_OPENAI=1 AZURE_OPENAI_API_KEY=… \
  AZURE_OPENAI_ENDPOINT=https://YOUR-RESOURCE.openai.azure.com \
  AZURE_OPENAI_DEPLOYMENT=YOUR-DEPLOYMENT \
  cargo test -p nodecraft-providers --test live_llm live_azure_openai
```

### Amazon Bedrock (#46)

Select **GPT OSS 120B (Bedrock)** or **GPT OSS 20B (Bedrock)** on a text generation card. They
send Bedrock's model ids `openai.gpt-oss-120b-1:0` and `openai.gpt-oss-20b-1:0` to the
OpenAI-compatible Chat Completions route on `bedrock-runtime`, which AWS documents at
`https://bedrock-runtime.{region}.amazonaws.com/openai/v1/chat/completions` with a Bedrock API
key as `Authorization: Bearer` ([Chat Completions API](https://docs.aws.amazon.com/bedrock/latest/userguide/inference-chat-completions.html),
[API keys](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-use.html), and the
[gpt-oss-120b](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-openai-gpt-oss-120b.html)
and [gpt-oss-20b](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-openai-gpt-oss-20b.html)
model cards, checked 2026-11-03). Both are text-only with a 16K output cap, sent as
`max_completion_tokens`.

For native desktop/CLI use, create a Bedrock API key in the Bedrock console, save it with
`keys.set` as account `bedrock` (or the API keys panel), and set the Region in settings:

```toml
[providers]
bedrock_region = "us-east-1"
```

The Region must be a code such as `us-east-1` or `us-gov-west-1`; anything else, including a URL,
refuses before a request. Partitions not on `amazonaws.com` (China, European Sovereign Cloud,
isolated US Regions) are not supported. The key comes
only from the keychain: NodeCraft never reads `AWS_BEARER_TOKEN_BEDROCK`, `AWS_ACCESS_KEY_ID`,
AWS profiles, SSO caches or instance metadata. The browser has no Bedrock settings panel.

**AWS access keys and SigV4 (#1163).** Instead of a Bedrock API key, store standard AWS
credentials with `keys.set` or in the API keys panel, whose Provider menu lists them after Amazon
Bedrock as AWS access key ID, AWS secret access key, AWS session token and AWS expiry time:

| Account | What |
|---|---|
| `bedrock:aws-access-key-id` | The access key ID (`AKIA…`, or `ASIA…` for temporary credentials) |
| `bedrock:aws-secret-access-key` | Its secret access key |
| `bedrock:aws-session-token` | Temporary credentials only: the session token |
| `bedrock:aws-expiration` | Temporary credentials only: their expiry, RFC 3339 (`2026-11-08T20:00:00Z`, the `Expiration` that `aws sts get-session-token` or `aws configure export-credentials` print) |

When the `bedrock` account holds an API key it is used and the AWS accounts are not read. Without
one, an access key ID and secret sign every request with AWS Signature Version 4 (service
`bedrock`), on the OpenAI-compatible route (which AWS documents with SigV4 too) and on Converse,
whole and streamed. The signature covers `host`, `x-amz-date`, `x-amz-content-sha256` (the
body's SHA-256), `x-amz-security-token` and `content-type`, and goes only to
`bedrock-runtime.{region}.amazonaws.com` over HTTPS. Stored credentials past their expiry (30
seconds early) are refused before anything is sent. A refused signature, a clock more than about
15 minutes off (`RequestTimeTooSkewed`, "Signature expired") and an expired token are
Authentication errors that say what to fix, in NodeCraft's words: AWS's own message can quote the
signed request. A keychain entry holds at most 1024 characters, so a longer session token can't
be stored yet. FIPS endpoints (`bedrock-runtime-fips…`) and the China, European Sovereign Cloud
and isolated partitions are not supported. `keys.test` can't check these accounts (no free request does). The signer is pure
Rust (`nodecraft_providers::aws`) and builds for the browser; it passes AWS's published SigV4
test suite. See [the decision](decisions/2026-11-08-bedrock-sigv4-aws-credentials.md).

**Native Converse (#1150).** `Endpoint::bedrock_converse(region, key)` speaks Bedrock's own
[Converse](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html) and
[ConverseStream](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_ConverseStream.html)
API (`POST /model/{modelId}/converse` and `/converse-stream`) with the same key, Region rules and
keychain account, as `Dialect::Converse`. AWS documents Bedrock API keys as
`Authorization: Bearer` for Converse
([API keys](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-use.html), checked
2026-11-08). It carries the system prompt, text, images (PNG/JPEG/GIF/WebP, at most 3.75 MB each),
PDFs (at most 4.5 MB each, with text beside them), tool calls and results, and the model's
reasoning blocks back unchanged. Streamed replies are AWS event-stream frames, read by a bounded
parser that checks both CRC32 checksums and caps each frame at 1 MiB. It is not through
`rig-core` (which has no Bedrock provider) and needs no AWS SDK, so it builds for the browser too.
The catalog's two GPT OSS cards keep the OpenAI-compatible route; no card uses Converse yet.
`LlmClient::bedrock_converse(region, auth, http)` (and `bedrock_chat` for the OpenAI route) take
either a `BedrockAuth::ApiKey` or `BedrockAuth::Aws` credentials. See
[the decision](decisions/2026-11-08-bedrock-native-converse.md).

AWS's pricing page lists these models' rates per service tier for one Region only, so the cards
use `ByUsage`: the picker says
**Usage based (USD)** and run confirmation requires explicit unknown-price acceptance. Bedrock
returns token usage, not a charge, so no exact dollar cost is settled. `keys.test` answers
unverifiable: `bedrock-runtime` has no OpenAI model list, and NodeCraft knows no free,
Region-independent check. Chat completes at submit with no remote job to poll or cancel; no
idempotency is documented, so an uncertain submission is never retried automatically. Offline
contract tests cover the regional URL, Region validation, key secrecy, usage, streaming, errors
and the synchronous lifecycle. The opt-in smoke test costs tokens and was not run for this
addition:

```sh
NODECRAFT_LIVE_BEDROCK=1 BEDROCK_API_KEY=… BEDROCK_REGION=us-east-1 \
  cargo test -p nodecraft-providers --test live_llm live_bedrock46
```

The Converse smoke test (streamed, whole, and one tool call; pick the model or inference profile
with `NODECRAFT_LIVE_BEDROCK_CONVERSE_MODEL`) was not run either:

```sh
NODECRAFT_LIVE_BEDROCK_CONVERSE=1 BEDROCK_API_KEY=… BEDROCK_REGION=us-east-1 \
  cargo test -p nodecraft-providers --test live_llm live_bedrock_converse1150
```

The SigV4 smoke test (Converse streamed and whole, then the OpenAI-compatible route, signed with
AWS access keys; `BEDROCK_AWS_SESSION_TOKEN` is optional) was not run either:

```sh
NODECRAFT_LIVE_BEDROCK_SIGV4=1 BEDROCK_AWS_ACCESS_KEY_ID=… BEDROCK_AWS_SECRET_ACCESS_KEY=… \
  BEDROCK_REGION=us-east-1 cargo test -p nodecraft-providers --test live_llm live_bedrock_sigv4_1163
```

Keys are read when an adapter is first built, which can show a keychain prompt, so hosts build
adapters off the UI thread and only for the providers a run uses; each run gets a fresh routing
from the adapters already built. ComfyUI's token is optional: a keychain that can't be opened or
was refused means no token, not no ComfyUI. The app makes `install_salt` once and saves it at once;
with read-only settings none is made and ComfyUI stays off.

Older Workflow cards may lack stored partner-node names. In the desktop, refreshing their
selected server installs runtime evidence from `/object_info`, so quotes and budget admission
treat matching partner nodes as unknown paid work. Identical refreshes and checks of unrelated
profiles preserve an open quote. This evidence is not persisted in the project: before a refresh
in a new session, and in CLI, MCP or serve hosts that do not install the desktop refresh result,
legacy cards retain their previous pricing behavior. Reimporting with a current server list
stores partner names on the card and avoids that host/session limitation.

In the browser, the same server addresses, custom base URLs and installation salt persist only for this origin,
separately from API keys. Open Providers to edit them; a failed save keeps the previous settings.
ComfyUI and LiteLLM must allow this page's origin in their CORS settings, and an HTTPS page may
block an HTTP endpoint. `options.refresh` runs asynchronously on the page and hands its option
lists to the next frame; changing server addresses cancels an old endpoint's pending list.

### Testing a key

`keys.test {account}` (the keys panel's **Test** button, #237) checks the stored key with one GET
that costs nothing. The key is read from the keychain only (never the environment), sent as a
secret header to the provider's own API with redirects not followed, and never logged or put in an
error; replies are never quoted. The answer comes from the HTTP status alone:

- `{result: "verified", masked}`: the provider answered a request that needs a valid key. Checked
  this way: `openai` (model list), `anthropic` (model list), `gemini` (model list), `replicate`
  (account), `elevenlabs` (voice list), `tripo` (balance), `meshy` (balance), `higgsfield` (Soul ID
  list), `openrouter` (the key's own details), and `comfyui:*` (`/system_stats` on the server in
  settings with that address, when it refuses the same request without the token).
- `{result: "unverifiable", reason, masked}`: `ollama` and `lmstudio` take no key; every other
  account (`fal`, `seedream`, `kling`, `google-cloud`, `comfy-cloud`) has no known free
  check, so nothing is sent. A `comfyui:*` token is unverifiable when its server answers without
  a token too, when no server in settings has its address, or when the token may not go to that
  address (see [Server addresses and tokens](#server-addresses-and-tokens)).
- **Rejected:** a 401 (or Google's `API_KEY_INVALID`) is an `Authentication` error whose message
  starts with `rejected:`. A 403 is one too, starting `rejected or not allowed:`, since a valid key
  can be refused for its region, a disabled API or scoped permissions. Rate limiting is `Busy`;
  redirects, other statuses, a reply that isn't JSON and network failures are `Network` or
  `Timeout` errors that claim no verdict (only a 5xx suggests trying again later); a missing key is
  `NotFound`.

The check runs on the keychain thread using the runs' runtime and HTTP client, so the window never
waits. The keychain thread waits for the check, though, so while a test is out (at most 25 seconds,
for a slow or unreachable provider) other key requests, such as **Save**, **Check** or **Remove**,
wait behind it. Hosts without the run host (`nodecraft-cli`, the browser, or a desktop app whose
run host couldn't start) answer `Unsupported` at once. MCP clients can't run it (see
[MCP](mcp.md)).

## Chat conversations and tools

`llm::ChatRequest` is a whole conversation: user messages (text, images, tool results) and
assistant messages (text, tool calls), plus the `tools` the model may call. Both dialects take the
same request.

- **Append the reply as it is.** `ChatResponse::message` is the reply as an assistant message.
  Push it onto `messages` unchanged before the next turn. Claude's thinking blocks come back as
  `Part::Opaque` and must be sent back untouched, or the model loses its earlier reasoning. They
  are left out when the conversation goes to an OpenAI-style endpoint.
- **Tool calls** are `Part::ToolUse` in the reply (`ChatResponse::tool_calls`). Answer every call
  in the next user message with a `Part::ToolResult` carrying its id; the request is refused
  before sending otherwise. Validate a call's `input` against the tool's schema before running
  it: a server can send arguments that aren't JSON, which arrive as a string.
- **No forced calls.** Tools are always offered as `auto`, because current Claude models reject
  forcing one. Name the tool in the prompt, check the reply for a call, and set `strict` for
  schema-valid arguments. OpenAI's strict mode also needs every property in `required` and
  `additionalProperties: false`.
- **Streaming** carries tool calls and thinking too: `chat_stream` passes text to the callback
  and returns the same `ChatResponse` as `chat`.
- **Jobs** (Text nodes) carry history as job inputs in order: `system`, then the user's text and
  images, and earlier replies as `assistant` text.
- **Usage**: token counts and any reported cost are in `ChatResponse::usage`. For jobs they are in
  the `Completed` result that `run_to_completion` returns.

## What every adapter does

The parts that don't depend on a provider's format live in `crates/providers/src/common.rs` (the wait
in `Retry-After`, choices and counts, data URIs, fetching a finished file) and `reason.rs` (a
provider's words made safe to show, lost connections). `conformance_tests.rs` runs every adapter's
fixtures through the same checks:

- a documented refusal releases the charge and says what to change; any other failure of the paid
  request stays possibly billed
- a rate limit keeps the wait the provider asked for
- a finished file that can't be fetched yet is fetched again after the wait its host asked for, with
  no second job and without the key
- cancelling a job that has finished, or finishes all the same, keeps its result. The runner sees to
  that for every adapter: after a cancel the provider took, it asks how the job is doing
  ([decision](decisions/2026-12-22-a-cancel-never-drops-a-result.md)). An adapter only has to leave
  the result there: where a job is stopped by deleting it, it reads the job first and refuses once it
  has finished
- the key and signed links are never shown

A new adapter adds a row there.

## Submission certainty

`RunFailure::uncertain` describes an interrupted or ambiguous submit with no returned handle.
A false value alone does not establish that a run was unbilled: a handle independently proves
provider acceptance and possible billing. Cancellation set before the engine starts reserves nothing;
cancellation while its future is pending may already have reached the provider and keeps the
estimate as an unresolved charge. Constructing a submit future itself may have side effects.

The evidence-aware submission path separates request delivery from whole-operation
nonacceptance. Native reqwest request building can prove a request was not executed; once
`execute` is invoked, every later error is unknown, including connection failures and redirects.
Responses, status errors, parsing, body limits and stream sink failures cannot undo possible
delivery. Browser fetch stages remain unknown.

A native request-builder failure returns terminal `UnsupportedInput` with the static diagnostic
`HTTP request could not be constructed`; request URLs, header values and the underlying builder
error are excluded. This applies to ordinary and streaming requests, including a later redirect
hop. An earlier hop may already have delivered the request: a later builder failure does not
establish whole-operation nonbilling, erase that uncertainty or release its reservation.
Execution, connection and timeout errors retain their existing classifications. The audited LLM path releases a fresh
reservation immediately when its complete submission proves no delivery; earlier ambiguous
attempts remain charged even when a later attempt fails locally.

HTTP middleware must propagate delivery contexts through every relevant request, but context
forwarding alone is insufficient. A wrapper with side effects outside the inner request,
including effects when constructing its future or outstanding work, must not promote an inner
not-sent proof to proof of the whole wrapper attempt. Keep the whole operation unknown or
discard inner affirmative evidence unless the entire wrapper is audited and all relevant work
participates in its scope. Existing code has no such side-effecting wrapper. Unaudited wrappers
default to unknown; observing zero socket accepts or matching an error kind grants no positive
evidence. This is an adapter contract, not a sandbox or an automatic enforcement guarantee.
Browser delivery remains conservative.

The audited LLM Provider path can certify a whole submission after local validation or a native
pre-execute build failure, with no earlier possible delivery or outstanding work. Gemini Images
can certify pure local validation failure, but deliberately marks delivery unknown before
constructing its no-redirect HTTP future; a native builder failure there remains conservative.
Legacy Provider and Http implementations default to unknown before their future constructors
are called, for **all** error kinds. Comfy remains conservative because submission may query
history/queue/catalogs, upload inputs and dispatch a prompt. A generic Auth, RateLimited or
UnsupportedInput error is not proof of nonbilling.

**Documented refusals (#631).** An adapter may prove that a create was refused, which releases the
reservation and lets a rate limit be retried with back-off. It takes both of these, from the reply
to the paid request itself: a status the provider documents for a request it doesn't take, and
that provider's own error body, parsed. Anything else (a 5xx, a redirect, a lost or oversized
reply, a proxy's error page, a body that also names a task) stays possibly billed, and the message
says so. What counts, checked 2026-12-22:

| Adapter | Statuses | Body |
|---|---|---|
| ModelArk (Seedance, Seedream) | 400, 401, 403, 404, 429 | an `error.code` its error table lists for that status, except `Output…SensitiveContentDetected`: that content was already made |
| Black Forest Labs | 400, 401, 402, 403, 422, 429 | `detail` or an error message |
| Runway | 400, 401, 429 | `error` |
| Meshy | 400, 401, 402, 403, 422, 429 | `message` |
| fal | 401, 403, 404, 429 from the queue | `detail` as text, no `request_id` |
| Replicate | 401, 402, 422, 429 | `detail`, no `id` |
| Stability | the statuses its reference lists | `id`, `name` and `errors` |
| Magnific | 400, 401 | `message`, or problem details |
| Gemini Video, Gemini Images | 400, 401, 402, 403, 404, 429 | a code its error table lists for that status |
| Google Cloud (Veo, speech, images) | 400, 401, 403, 404, 429 | the canonical `error.status` for that status |
| OpenAI audio and images | 400, 401, 403, 429 | `error.type` and `error.code` from its error codes; a safety refusal is not one |
| Tripo, Kling, Higgsfield | see their sections | their own error codes |

fal's 422 is a model's own refusal of its input and may be charged, so it is explained but proves
nothing.

These replies prove a refusal only as the answer to the create. The same status and body from a
later status check or cancel is about that request: the provider already has the job. Its message
says so ("the Meshy status check failed (HTTP 402): …; a submitted generation may still run and be
billed") and never asks a person to run it again (`reason::About`).

**Reasons.** A provider's own words are shown when they say what to change ("num_images: must be at
most 4"). They come only from the documented message fields, are cut to a short line, and are left
out whole if they hold the key or a piece of it (`sk-ab***wxyz`), a signature, or anything that
looks like a token or encoded data, broken into lines or not (`crates/providers/src/reason.rs`). Any
other link in them, such as one to a help page, is shown as "(link)", with or without its
`https://`. The request is never quoted back. Runway asks that a failed task's text not be shown, so
a failed Runway task is described in NodeCraft's words.

Scopes are invocation-local, monotonic and closed once finalized. Unknown or dropped child
work cannot certify another request, and a later local failure cannot erase an earlier ambiguous
reservation. There are no public positive proof constructors. These are audited adapter
contracts, not a sandbox for unrelated side effects in arbitrary Rust code. Direct chat/HTTP
Result APIs and the usage log format are unchanged. No message text, HTTP status alone or
connection heuristic establishes nonbilling.

## Connections that stall

The native client gives a server 10 seconds to accept a connection, and a reply that has begun 2
minutes between two pieces of it (10 minutes for a chat, streamed or not, whose model may answer at
once and then think in silence). Before that, only the request's own total timeout applies: a
provider that answers synchronously may take minutes to send its first byte. A server that can't be
reached is reported as such, by its host name only, and one that stops halfway as having stopped
responding. Adapters keep those words and add that a paid request may still be billed; any other
transport error could quote a link, so it is shown only as failed. Neither proves that a paid
request was not billed. The browser build has the total timeout only.

## Jobs at once

A run sends each provider at most 4 jobs at once. A provider with a lower or higher documented
limit sets its own, `Provider::max_jobs_at_once`: Black Forest Labs 6 (Kontext max's limit), Meshy
10 (its Pro plan's) and Tripo 5 (its P series' limit). A ComfyUI server's "jobs at once" and a provider
package's `concurrency` work the same way. Such a limit is one number for the account or server,
so it is counted over every run of the app: a job over it waits in the queue instead of being
refused by the provider, and while two runs share a provider the one with fewer jobs there goes
first. Jobs picked up again after a restart are not counted. See the
[decision](decisions/2026-12-22-provider-limits-over-every-run.md).

## How long a job may take

A job that a provider queues has two limits (`task::RunLimits`). It may run for one hour, counted
from when the provider first says it is running; before that it may wait in the provider's queue
for six hours. A provider that never says a job is running is held to the longer of the two.
Past a limit NodeCraft asks the provider to cancel, and the step fails as expired; it may already
have been charged. A job that finishes just then keeps its result. A provider can set its own running limit (`Provider::job_deadline_ms`). A local
ComfyUI server has none: a long video may render for as long as it takes, and **Cancel** stops it.

## Results too large to fetch

A ComfyUI or Comfy Cloud run can save more than NodeCraft fetches: 256 MiB per file and per run, and
512 files from a ComfyUI server or 256 from Comfy Cloud. What fits is recorded on the card. The
rest stays on the server, and a warning names those files and where they are; `run.jobs` gives the
same text as the job's `note`. A result that has to be held says it in its reason, also after a restart.
When nothing fits, the step fails with that explanation; for Comfy Cloud it says first that the job
may have been billed.

## Provider quotes

A catalog model priced `by_usage` has no price before it runs. When its provider can say what a job
would cost, `Provider::quote` answers with no idempotency key and spends nothing; the default
answer is "unsupported". `run.estimate` (same params as `run.quote`) asks the run host to build
each by-usage job exactly as the run would send it (a card that keeps or reuses a result sends none)
and quote it on the same provider instance; the
answers arrive as `RunNotice::Estimated`, carrying the request id the command returned, and are
kept by the session for that provider routing for ten minutes. Asking sends the job's inputs, so an
image is uploaded to the provider before anyone accepts the run; nothing is charged.
`run.quote` and `run.start` then price a by-usage step at the dearest of its jobs' quotes, when
every one of its jobs was quoted, list it in `quoted`, and check budgets against it. A job whose
quote failed, timed out (60 s) or wasn't asked (its inputs are made earlier in the same run) keeps
the step unknown before execution. New quotes change the quote token, so a run quoted before
them must be quoted again. The desktop confirmation asks for estimates by itself when part of the
price is unknown (also when a budget refuses that unknown part), says the inputs are sent while it
asks, then re-prices. Mock fixtures cover this (`MockProvider::with_quote`); nothing
here calls a real provider in tests. Native CLI `quote`/`run --estimate` and standalone MCP also
wait for their matching terminal estimate before the next quote; see [MCP server](mcp.md#tools)
for the result fields, input-upload behavior and timeout.

## Live tests

Live smoke tests are opt-in and never run in CI. Each costs a few tokens:

```sh
NODECRAFT_LIVE_OPENAI=1 OPENAI_API_KEY=… cargo test -p nodecraft-providers --test live_llm
NODECRAFT_LIVE_ANTHROPIC=1 ANTHROPIC_API_KEY=… cargo test -p nodecraft-providers --test live_llm
NODECRAFT_LIVE_OLLAMA=1 cargo test -p nodecraft-providers --test live_llm
NODECRAFT_LIVE_DEEPSEEK=1 DEEPSEEK_API_KEY=… cargo test -p nodecraft-providers --test live_llm   # likewise MISTRAL, GROQ, XAI
NODECRAFT_LIVE_COHERE=1 COHERE_API_KEY=… cargo test -p nodecraft-providers --test live_llm     # likewise TOGETHER, MOONSHOT, ZAI, MINIMAX, PERPLEXITY, HYPERBOLIC, MIRA
NODECRAFT_LIVE_VERTEX=1 GOOGLE_CLOUD_KEY_FILE=… cargo test -p nodecraft-providers --features google-gemini-llm --test live_llm live_vertex1151
NODECRAFT_LIVE_COMFYUI=1 cargo test -p nodecraft-providers --test live_comfyui   # reads /object_info only
NODECRAFT_LIVE_COMFYUI=1 cargo test -p nodecraft-engine --test it comfy_examples  # runs examples/comfyui, no model files
NODECRAFT_LIVE_COMFYUI=1 cargo test -p nodecraft-cli live_comfyui                 # the same through the command line's import and run
```

## OpenAI Images

`openai_images::OpenAiImages` implements the normal Provider interface behind `openai-images`.
Supply a validated Secret and an Http transport; the adapter never reads a keychain, environment,
project credential or file path. Production requests go only to api.openai.com. The native
Reqwest transport opts into send_no_redirect: no redirect, including one to the same origin,
may forward reference images. Other Http implementations must explicitly implement that operation;
its default refuses before invoking legacy send. Builtin browser execution refuses before fetch;
the library feature still compiles for wasm. The shipping RunHost resolves wired image assets
for catalog editing; an offline real-adapter regression covers this path alongside Gemini and Seedream.

Official [image generation](https://developers.openai.com/api/docs/guides/image-generation)
and [API reference](https://developers.openai.com/api/reference/resources/images) were checked on
2026-10-18. The supported wire IDs are gpt-image-2.5-sunburst-2026-09-08 and
gpt-image-2.5-flare-2026-09-08, embedded as two separate catalog entries. Account/model access or
organization verification may still be required. No floating fallback model is selected.

Pass one prompt Text input, ordered image/reference Media inputs (at most 16), and optionally one
mask. No references means generation; references mean one multipart edit request. A mask applies
to the first reference; both must be PNG with matching dimensions and the mask must have alpha.
Other references accept verified PNG/JPEG/WebP. Masking is guidance rather than pixel-exact editing.
Parameters are size (1024x1024,1536x1024,1024x1536,auto), quality
(low,medium,high,xhigh,max,auto), background (opaque,transparent,auto), n (integer 1–10),
output_format (png,jpeg,webp), and output_compression (integer 0–100, JPEG/WebP only).
Transparency needs PNG/WebP. Unknown options and invalid combinations refuse before sending.
Inputs are sniffed and decoded within bounds; MIME labels alone are not validation.

One POST requests N outputs. A nonempty partial result is retained in order with its actual count;
there is no retry to fill missing images. Outputs are verified bytes, never automatically downloaded
provider URLs. Empty/excess or late-corrupt replies refuse the whole batch, potentially after billing.
Hard limits: prompt 32,000 Unicode scalars / 128,000 UTF-8 bytes; request metadata 256 KiB; input 8 MiB each,
48 MiB aggregate; complete request 64 MiB; response 65 MiB; decoded output 8 MiB each/48 MiB aggregate;
image edges 4096, pixels 16,777,216 each / 32 million aggregate; codec allowance 128 MiB per image operation.
One image is decoded at a time. Limits may only be lowered. N=10 supports ten small images; it does
not guarantee ten near-limit images fit. JSON admission bounds depth/fields/decoded strings before
owned unescaping, then strict base64 sizes are checked across the batch before payload allocations.
These bound operation-owned extents, not allocator RSS, host concurrency or network/codec internals.

Composite pricing uses ByUsage: quote is unknown, not free. Every finite cap (including zero) refuses
an unknown paid registration Some(JobPrice { estimate: None, .. }) before submit. Raw price=None is
an existing trusted-host local/free bypass; neither Provider nor ProviderRunner enforces command
partial-price consent. The run.quote/run.start authorized host path owns that consent. No numeric
pre-submit/capped desktop execution is supplied here. Optional token totals remain counts;
Usage.cost stays None rather than labelling a standard-rate estimate as an actual provider invoice.
Malformed or inconsistent optional token usage is discarded as a whole while valid image outputs
are retained. Missing detail members, invalid count types, overflow and mismatched totals leave
usage unknown, not zero. This does not bypass JSON/UTF-8, depth, field, value or metadata limits,
nor base64, MIME, alpha, count, pixel or codec validation. At most 64 JSON fields and 256 values at
depth 16 are admitted; arbitrary future response expansion is not guaranteed.
Without an independently supplied estimate or exact monetary cost, current main may produce no
money ledger row. Do not interpret that absence as zero spend.

There is no documented server idempotency guarantee in this adapter. A lost reply can have been
billed. The captured provider's retry_ambiguous_submit=false policy makes uncertain no-handle
failures terminal in the engine, with their original diagnostic and conservative reservation handling.
Legacy providers keep their existing retry policy; genuine handles and affirmative no-send failures
retain normal resume/retry semantics. Direct clients, manual requeue/new requests, concurrent callers
and cold reconstruction can still submit again: a matching local key is not remote deduplication.
Hosts must disclose prior uncertainty before an explicit new paid attempt.
A documented refusal with OpenAI's own error body (see "Submission certainty") made no image: it
releases the reservation, shows OpenAI's reason, and a rate limit is tried again after its wait. A
429 with any other body, a 503 (overloaded), a safety refusal and a lost reply stay possibly billed
and are terminal for a submission with no handle. The 180-second timeout bounds
local waiting; high quality or larger N can exceed it, losing a possibly paid reply. It does not
cancel remote work. Builtin wasm refuses before fetch, but the legacy Provider boundary remains
conservatively uncertain; that refusal carries no whole-submit positive no-send attestation. Dropping a pending future
stops local waiting only; poll/cancel cannot invent a resumable handle or confirm remote cancellation.
A custom Http is a trusted Rust implementation, not a sandbox or a positive nonbilling proof.

Synthetic official-shape fixtures and authored tiny images cover all modes, options, resource/error
boundaries, native redirect refusal and actual runner composition. The live smoke test is ignored,
never runs in CI, and requires fresh human spending authorization plus both
NODECRAFT_LIVE_OPENAI_IMAGES=1 and NODECRAFT_LIVE_OPENAI_IMAGES_ACKNOWLEDGE_COST=1 before it
reads OPENAI_API_KEY. Explicit --ignored selection is also required. No paid call was used to
validate this adapter. Ordinary cargo xtask ci enables the feature for tests/Clippy/wasm.

## Google TTS (`google-tts` feature)

`GoogleTts` speaks text with Cloud Text-to-Speech (#21), signed in with the same service account
as Veo (see below). Enable the *Cloud Text-to-Speech API* in the account's project; Gemini voices
also need the *Vertex AI User* role. Each line is one `POST
https://texttospeech.googleapis.com/v1/text:synthesize`, billed to the account's project
(`x-goog-user-project`), and returns one MP3 inline.

- **Classic voices**, one model per family because each family has its own price:

  | Model | Voices | Price per 1M characters | Rate | Pitch |
  |---|---|---|---|---|
  | `google-tts.chirp3-hd` | `en-US-Chirp3-HD-…` | 30 USD | 0.25–2 | — |
  | `google-tts.neural2` | `en-US-Neural2-…` | 16 USD | 0.25–4 | ±20 |
  | `google-tts.wavenet` | `en-US-Wavenet-…` | 4 USD | 0.25–4 | ±20 |
  | `google-tts.standard` | `en-US-Standard-…` | 4 USD | 0.25–4 | ±20 |
  | `google-tts.studio` | `en-US-Studio-…` | 160 USD | 0.25–4 | — |

  The card offers a few US English voices; `voice_name` takes any voice of the model's family in
  any language (`de-DE-Neural2-B`), and the language is read from the name. A voice of another
  family is refused before sending, so a run is never billed at another family's price than the
  one quoted. The text may be plain or SSML (`input_format`), at most 5,000 bytes. Google counts
  every character sent, SSML tags included, and so does the recorded cost. There is no quote
  before the run.
- **Gemini voices:** `google-tts.gemini-2.5-pro`, `gemini-2.5-flash`, `gemini-3.1-flash`
  (preview) and `gemini-2.5-flash-lite` (preview). One of the 30 prebuilt voices (default Kore),
  a BCP-47 `language_code` (default `en-US`), and an optional `style` prompt ("Say this warmly,
  slowly"). Naming both `speaker_1` and `speaker_2` (letters and digits) with a voice each makes
  a dialogue: lines in the text start with a speaker's name and a colon. Flash-Lite speaks with
  one voice only. Text and style are at most 4,000 bytes each. Gemini-TTS is billed by tokens
  (for example 2.5 Flash at 0.50 USD per 1M input and 10 USD per 1M output tokens), and the
  reply reports none, so the catalog marks these `by_usage`: no price before the run, and none
  after it.
- **Flow:** everything is checked before the free token exchange; the synthesis request is the
  paid step and is never replayed. A 400, 401, 403, 404 or 429 that carries Google's matching
  error status is a refusal made before any speech, so it isn't billed; anything else (a 5xx, a
  lost reply, an unreadable body) may have been. A 400 quotes Google's explanation (a bad voice,
  language or SSML), unless it echoes the token. The audio must sniff as MP3 and stay under
  16 MiB. No redirects are followed. There is nothing to poll or cancel.
- **Not verified live:** whether Studio voices take a pitch (it isn't sent), and whether the
  preview Gemini model names stay as they are. The 5,000-byte classic limit is on Google's quotas
  page. Only the service account's own project is billed; no quota-project header is sent, so
  classic voices need no IAM role.
  Spending money needs authorization. With it, run `NODECRAFT_LIVE_GOOGLE_TTS=1
  NODECRAFT_LIVE_GOOGLE_TTS_ACKNOWLEDGE_COST=1 GOOGLE_TTS_KEY_FILE=/path/to/key.json cargo test
  -p nodecraft-providers --features http,google-tts --test live_google_tts -- --ignored`. It
  speaks one short Standard line and one Gemini 2.5 Flash line, well under 0.01 USD.

Contract checked 2026-10-23: [pricing](https://cloud.google.com/text-to-speech/pricing),
[`text:synthesize`](https://cloud.google.com/text-to-speech/docs/reference/rest/v1/text/synthesize),
[Gemini-TTS](https://docs.cloud.google.com/text-to-speech/docs/gemini-tts),
[Chirp 3: HD voices](https://cloud.google.com/text-to-speech/docs/chirp3-hd).

## Veo on Google Cloud (`google-veo` feature)

`Veo` runs Veo 3.1 on Vertex AI (#742). Since the Gemini API's Veo models were shut down, this is
how NodeCraft reaches Veo. It signs in as a Google Cloud **service account**:

- **The key.** Create a service account in a project with the Vertex AI API enabled, give it the
  *Vertex AI User* role, create a JSON key and paste the whole file as the `google-cloud` key. A
  key file is about 2.3 KB, more than a keychain entry holds everywhere. So only what signing
  needs is stored, as one line (`gsa1:<email>:<project>:<key id>:<p>:<q>`, the RSA key's primes in
  base64url). Files for other account types, other token endpoints or domain-scoped projects are
  refused without being quoted, as are RSA keys outside 2048–4096 bits. The `rsa` crate (pinned)
  does the signing.
- **Tokens.** The adapter signs a JWT (RS256, scope `cloud-platform`) and exchanges it at
  `https://oauth2.googleapis.com/token` for an access token. The token is held until five minutes
  before it expires, and the exchange is free. A 401 from Vertex AI drops the held token, so the
  next request gets a new one. A refused exchange is an `Auth` error naming the likely cause (a
  deleted key or a wrong clock).
- **Models:** `google-veo.veo-3.1` (`veo-3.1-generate-001`), `google-veo.veo-3.1-fast` and
  `google-veo.veo-3.1-lite`, run in the account's project at `us-central1`.
- **Modes:** all three make video from text. Veo 3.1 and Fast also take a first frame with an
  optional last frame, or one to three subject references (`referenceType: asset`, 8-second clips
  only). Images are PNG or JPEG, at most 20 MiB each and 60 MiB together, sent inline. Lite's image
  input isn't documented on Vertex AI, so Lite is text only.
- **Options:**
  - aspect ratio 16:9 (default) or 9:16
  - resolution 720p (default), 1080p, or 4K on Veo 3.1 only
  - 4, 6 or 8 seconds (default 8)
  - an optional seed

  Each run makes one clip, always with sound.
- **Flow:**
  - `POST …/publishers/google/models/{model}:predictLongRunning` is the paid step and is never
    replayed.
  - The returned operation name is the job's remote id. It is polled every 10 s with
    `POST …/{model}:fetchPredictOperation`. Only operation names of a known Veo model in `us-central1` are
    polled, and always at the account's own project.
  - The finished video comes inline (`bytesBase64Encoded`). It must sniff as MP4 and stay under
    128 MiB. A reply with only a Cloud Storage URI is refused, since no bucket is configured.
  - No redirects are followed.
  - A video removed by Google's safety filters is reported as blocked content with the filter
    categories, and so is an error carrying Google's support codes. Other failures carry Google's
    own message (see "Submission certainty").
- **Cost:** quoted before the run, at the list price per second of video with audio:

  | Model | 720p | 1080p | 4K |
  |---|---|---|---|
  | Veo 3.1 | 0.40 USD | 0.40 USD | 0.60 USD |
  | Fast | 0.10 USD | 0.12 USD | — |
  | Lite | 0.05 USD | 0.08 USD | — |

  The catalog prices this with `per_unit_by_choice`: the duration counts the seconds and the
  resolution picks the price. Operations can't be cancelled.
- **Not verified live:**
  - whether the pricing page's "/1 count" means per second
  - whether 4K is generally available
  - whether a video removed by the safety filters is billed
  - what the model page's "pay-as-you-go isn't supported" means (perhaps that a quota request is
    needed)

  Spending money needs authorization. With it, run
  `NODECRAFT_LIVE_GOOGLE_VEO=1 NODECRAFT_LIVE_GOOGLE_VEO_ACKNOWLEDGE_COST=1
  GOOGLE_VEO_KEY_FILE=/path/to/key.json cargo test -p nodecraft-providers --features
  http,google-veo --test live_google_veo -- --ignored`. It makes one 4-second 720p Fast clip, about
  0.40 USD.

Contract checked 2026-10-22: [Veo 3.1 model](https://cloud.google.com/vertex-ai/generative-ai/docs/models/veo/3-1-generate),
[video generation API](https://cloud.google.com/vertex-ai/generative-ai/docs/model-reference/veo-video-generation),
[pricing](https://cloud.google.com/gemini-enterprise-agent-platform/generative-ai/pricing) (section "Veo"),
[service-account JWT flow](https://developers.google.com/identity/protocols/oauth2/service-account).

## Gemini images on Google Cloud (`google-gemini-images` feature)

`GoogleGeminiImages` runs Google's Gemini image models on Vertex AI (#47), signed in with the same
`google-cloud` service-account key and tokens as Veo (see above). Imagen 4, the issue's original
target, is discontinued on Vertex AI, so this adapter covers the image models that replace it.

- **Models:** `google-gemini-images.3.1-flash` (`gemini-3.1-flash-image`), `3-pro`
  (`gemini-3-pro-image`), `nano-banana-2.1` (`gemini-nano-banana-2.1`), `3.1-flash-lite`
  (`gemini-3.1-flash-lite-image`) and `2.5-flash` (`gemini-2.5-flash-image`, deprecated). They run
  in the account's project on the `global` endpoint, the only one the Gemini 3 image models are
  served on.
- **Modes:** text → image, and a prompt with reference images → image (`edit`): up to 14 images,
  3 on 2.5 Flash. Images are PNG, JPEG or WebP, at most 7 MB each and 48 MiB together, sent
  inline; one whose bytes don't match its type is refused before anything is sent.
- **Options:** aspect ratio (1:1 by default; the ten standard ratios, plus 1:4, 4:1, 1:8 and 8:1
  on 3.1 Flash, the only model documented with them) and, on 3.1 Flash, 3 Pro and Nano Banana 2.1, image size 1K (default), 2K or 4K.
  Flash-Lite makes 1K only and 2.5 Flash has one size. 3.1 Flash's 512 size isn't offered:
  Vertex AI's `imageConfig` documents only 1K, 2K and 4K.
- **Flow:** one `POST …/locations/global/publishers/google/models/{model}:generateContent` with
  `responseModalities` TEXT and IMAGE and `candidateCount` 1. It is the paid step and is never
  replayed after a lost reply; there is nothing to poll or cancel. Images come back inline. Each
  must decode to at most 32 MiB (64 MiB together, 96 MiB for the whole reply) and sniff as the PNG,
  JPEG or WebP it claims to be, with a header of at most 16,384 pixels a side and 64 Mi pixels;
  thinking parts are skipped. A reply may hold more than one image,
  and every one becomes an output.
- **Refusals and filters:**
  - a blocked prompt (`promptFeedback.blockReason`) or a reply whose images were removed by a
    safety, recitation, blocklist or Model Armor filter is reported as blocked content, with
    Google's code
  - a reply with no image and no filter reason is a failed job, quoting the model's text
  - a 401 drops the held token; 403 names the Vertex AI API and the Vertex AI User role; 429
    keeps Google's `Retry-After`
- **Cost:** quoted before the run as one image at the chosen size, from the pricing page's
  tokens per image at the model's image output rate:

  | Model | 1K | 2K | 4K |
  |---|---|---|---|
  | 3.1 Flash Image | 0.0672 USD | 0.1008 USD | 0.1512 USD |
  | 3 Pro Image | 0.1344 USD | 0.1344 USD | 0.24 USD |
  | Nano Banana 2.1 | 0.0336 USD | 0.0504 USD | 0.1134 USD |
  | 3.1 Flash-Lite Image | 0.0336 USD | — | — |
  | 2.5 Flash Image | 0.0387 USD (one size) | — | — |

  The catalog prices this with `per_unit_by_choice` and a fixed count of one image. A finished run
  is charged what the reply measured (`usageMetadata`): prompt tokens, reference images included,
  at the input rate, and reply tokens at the image output rate. That covers reference images and
  replies with several images. The reply's few text tokens are charged at the image rate (a little
  over), and thinking tokens, which Google bills at the text rate, aren't charged (a little under).
  The quote leaves out the prompt and reference images, so an edit run is charged more than it
  was quoted: with 14 references, about 12% more on 3 Pro or 3.1 Flash. A budget that admits the
  quote can be passed by that much.
- **Not verified live:**
  - whether a reply whose images were filtered is billed (it is treated as possibly billed, so it
    is not marked refused)
  - `imageConfig` is marked deprecated in favour of a newer response-format field; the documented
    `imageConfig` is what is sent

  Spending money needs authorization. With it, run
  `NODECRAFT_LIVE_GOOGLE_GEMINI_IMAGES=1 NODECRAFT_LIVE_GOOGLE_GEMINI_IMAGES_ACKNOWLEDGE_COST=1
  GOOGLE_GEMINI_IMAGES_KEY_FILE=/path/to/key.json cargo test -p nodecraft-providers --features
  http,google-gemini-images --test live_google_gemini_images -- --ignored`. It makes one 1K
  Flash-Lite image, about 0.034 USD.

Contract checked 2026-10-23: [3.1 Flash Image model](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/gemini/3-1-flash-image),
[image generation](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/capabilities/image-generation),
[`generateContent`](https://cloud.google.com/vertex-ai/docs/reference/rest/v1/projects.locations.publishers.models/generateContent),
[pricing](https://cloud.google.com/gemini-enterprise-agent-platform/generative-ai/pricing).

## Gemini chat on Google Cloud (`google-gemini-llm` feature)

`LlmClient::vertex` runs Gemini chat on Vertex AI (#1151), signed in with the same `google-cloud`
service-account key and tokens as Veo, in the account's own project. It speaks Google's
`generateContent` through `rig-core`'s Gemini wire over NodeCraft's own transport, as the other
chat dialects do (`Dialect::Gemini`, `crates/providers/src/llm/gemini.rs`); the access token is a
secret header the transport adds and never reaches the crate, logs or errors.

- **Where:** `POST https://{location}-aiplatform.googleapis.com/v1beta1/projects/{project}/locations/{location}/publishers/google/models/{model}:generateContent`,
  or `:streamGenerateContent?alt=sse` when streamed. The `global` location, the default, is
  served from `aiplatform.googleapis.com`, and is the one to use unless data must stay in a
  region. Gemini 3.8 Flash is served at `global`, in the `us` and `eu` multi-regions, and in
  `northamerica-northeast1` and `asia-northeast1` (its model page, read 2026-12-18); another
  region answers every run with `NOT_FOUND`. Set a region in settings:

  ```toml
  [providers]
  google_cloud_location = "northamerica-northeast1"
  ```

  A location is `global` or a region code; anything else, including the `us` and `eu`
  multi-regions (served from other hosts), refuses before a request. `v1beta1` because Vertex AI
  documents function-call ids there only (needed by Gemini 3).
- **Model:** `google-gemini-llm.3.8-flash` (`gemini-3.8-flash`): text, and up to 16 images
  (PNG, JPEG, WebP; Gemini reads no GIF) with the prompt. Through `LlmClient` (the agent, chat):
  PDFs inline, tools, streaming. A tool's JSON Schema goes whole as `parametersJsonSchema`; Gemini
  has no strict mode.
- **Thought signatures:** Gemini signs its reasoning on a text or function-call part, and
  Gemini 3 refuses a later turn whose calls lost their signature. A reply keeps each signature as
  a `Part::Opaque` right after the part it signs, and thought summaries as `Part::Opaque`; both go
  back unchanged on the next turn. Calls written by another model go with Google's documented
  placeholder signature.
- **Stop reasons and errors:** `STOP` ends the turn (`ToolUse` with calls), `MAX_TOKENS` is
  `MaxTokens`; safety, prohibited-content, blocklist, SPII, Model Armor and recitation stops and a
  blocked prompt are `BlockedContent`; a malformed function call is `Malformed`. Errors by
  Google's status name: `UNAUTHENTICATED`/`PERMISSION_DENIED` are `Auth` (a 401 drops the held
  token), `RESOURCE_EXHAUSTED` is `RateLimited` (with `Retry-After`), `INVALID_ARGUMENT` is
  `UnsupportedInput` (a prompt past the context window as the context-limit error), `NOT_FOUND`,
  `UNAVAILABLE` (`Busy`), `DEADLINE_EXCEEDED` (`Timeout`), `INTERNAL` (`Server`).
- **Cost:** usage pricing. The reply's tokens are settled as input (prompt and tool-use prompt)
  and output (answer and thoughts); Google reports no charge. Standard PayGo on the global
  endpoint is 0.75 USD / M input and 3.75 USD / M output through 2026-12-31, then 1.50 and 7.50
  USD; regional endpoints cost 10% more, so no single rate is assumed. Chat has no idempotency
  key: a lost reply is never resent.
- **Not supported:** Vertex AI express-mode API keys
  ([decision](decisions/2026-12-18-vertex-chat.md)); Claude and other partner models on Vertex AI;
  listing models.
- **Not verified live:** the fixtures follow Google's documented shapes; run
  `NODECRAFT_LIVE_VERTEX=1 GOOGLE_CLOUD_KEY_FILE=/path/to/key.json cargo test -p
  nodecraft-providers --features google-gemini-llm --test live_llm live_vertex1151` (optionally
  `GOOGLE_CLOUD_LOCATION`, `NODECRAFT_LIVE_VERTEX_MODEL`) to check them. It makes a few short
  paid chats.

Contract checked 2026-12-18: [Gemini 3.8 Flash model](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/gemini/3-8-flash),
[function calling reference](https://docs.cloud.google.com/vertex-ai/generative-ai/docs/model-reference/function-calling),
[pricing](https://cloud.google.com/gemini-enterprise-agent-platform/generative-ai/pricing).

## Replicate predictions

The optional `replicate` adapter uses the public predictions API and two catalog-pinned model
versions, verified against their public schemas on 2026-10-18. SDXL supports 512/768/1024 dimensions,
one to four images, optional negative prompt and seed, and up to 100 inference steps. Its mask is a
PNG matching the upright input image: black preserves and white repaints. The small hello-world
model returns scalar text; text resembling a URL remains text. Runtime hints are provider-reported,
not measurements or price estimates. A pinned version may be retired or upgraded by the service;
returned model/version mismatches are refused rather than silently accepted.

Inputs use local data URIs only: PNG/JPEG/WebP file bytes before base64 are capped at 256,000 bytes each and 512,000 aggregate. The complete encoded JSON request has a separate 4 MiB cap. Every image header,
claimed MIME and aggregate geometry is checked before sequential codec validation. Images are capped
at 4096 per edge, 16,777,216 pixels each and 32,000,000 aggregate; codec allocation allowance is
128 MiB. The complete encoded request is admitted before URI construction. API replies are capped at
2 MiB, 64 non-input object fields plus 32 fields in the ignored root input subtree, 256 values
outside that subtree plus 256 inside it, and depth 16. The echo should be a copy of our own bounded
request and is still capped, so a long echo never crowds out the status, output and metrics it
accompanies. A borrowed lexical pass separately budgets the ignored root input echo, complete output, 256 KiB of other encoded string metadata, and 64 KiB of
framing/scalars/whitespace. Root input/output regions are exclusive; duplicate root regions are refused.
Before decoding, encoding or submitting, a conservative count reserves the input echo together with the
maximum admitted output and the other response regions. It allows ASCII-escaped Unicode and escaped
slashes, charges numeric spellings up to 64 bytes, and reserves 2,048 bytes for known absent SDXL
defaults/finite normalization. The 19-field pinned schema's absent defaults require less than 496 bytes;
this reserve does not promise unlimited future fields or arbitrary expanded equivalent JSON. A queued
null output remains possible even under lowered text limits. Impossible simultaneous maxima (such as
two control-heavy maximum text roles plus image and mask) are refused before a paid submit. Individual
input maxima therefore remain subject to this aggregate echo budget as well as the 4 MiB request cap.
Requested output cardinality is checked before typed deserialization/unescaping; bounded output arrays
then use ordinary serde parsing, not a custom visitor. No owned echoed-input tree is constructed.
Unknown echoed inputs/logs are ignored within their separate finite bounds. The input field allowance
covers the pinned 19-property SDXL schema up to the existing 32-parameter admission scale; it does
not promise arbitrary future schema expansion or increase the raw body/metadata/output budgets.

A versioned handle captures the pinned model, output shape and requested count. Even an immediately
finished prediction first publishes this handle. Polling and best-effort cancellation use only its
validated prediction ID. Lost poll/download replies can resume that prediction; ambiguous submission
without a handle is never automatically replayed. Explicit manual submission or a cold restart without
a retained handle can still incur a second charge. Cancellation is not proof that execution or billing
stopped: the prediction is read afterwards, and one that succeeded keeps its output. Partial nonempty success up to the requested count is accepted; expired outputs are reported
without automatic paid regeneration.

If a successful create reply fails full prediction admission, a separate complete bounded JSON
receipt can retain its unique canonical root ID and request one best-effort API cancellation.
That scanner validates UTF-8, JSON grammar/Unicode escapes, depth 16, 256-byte raw key spellings,
64-byte scalar spellings and a 128-byte decoded ASCII ID within the same 2 MiB response cap.
The ID uses fixed storage; bounded semantic decoding also recognizes escaped root ID/status keys
and status values without an owned JSON tree. Duplicate semantic IDs (even equal ones), nested-only
IDs, malformed or truncated bodies, excessive depth and missing response bytes cannot supply a
trustworthy receipt. Duplicate semantic statuses cannot confirm termination. Receipt recovery after
application field/region rejection never validates outputs; full prediction admission still refuses
escaped field names, even when the receipt permits cleanup. Only a matching
complete terminal-status acknowledgment is reported as terminal; HTTP success alone is insufficient.
The original failure diagnostic retains a safe ID and cancellation disposition for manual inspection.
It remains visible in the runner/Driver failure record until the host explicitly forgets that record;
it is not a durable typed resumable handle owner. No second create or output download is sent.
Cancellation failure, a dropped future/process or an unreceived ID can still leave remote work running.
An ID containing the configured credential is refused/redacted before handle publication or any
poll/cancel URL construction; that redacted ID cannot be recovered from the diagnostic. These guards
are not a sandbox for custom trusted Rust transports. Prior billing remains uncertain even after a
terminal cancellation status; no refund or whole-submit nonacceptance proof is inferred.

All output URLs are admitted before downloads: HTTPS on replicate.delivery or its subdomains, no
credentials/fragment/nonstandard port. Only API requests carry the bearer credential; output delivery
GETs have no Authorization header. API and delivery requests both refuse redirects, including
same-origin redirects. Inaccessible/expired links and refused output redirects have download-specific
diagnostics rather than API-key or create-acceptance advice. Each file is capped at 16 MiB and its actual HTTP response cap is reduced by the remaining
48 MiB aggregate allowance. PNG/JPEG/WebP bytes are decoded and validated before publishing the whole
Completed result. No partial result escapes after a late corrupt file. A download that fails is retried on the next
poll, at no cost. A failed prediction reports its own `error` text, and one SDXL's safety checker
stopped is blocked content. The lifetime budget includes
API bytes, retained output bytes, a bounded Vec-to-Arc copy and codec allowance; this is not an RSS bound.

Pricing is `ByUsage` USD with no fabricated estimate or actual cost. A paid registration with an unknown
estimate is refused under every finite budget cap, including zero. An explicitly uncapped host may
proceed after its own partial-price consent; absent monetary evidence can produce no money ledger row,
not a claim of free execution. `price=None` is reserved for trusted free/local host registration.
The library does not implement a desktop paid enqueue host. Native no-redirect HTTP is supported;
builtin browser HTTP refuses before fetch. Wasm compilation does not demonstrate browser networking.
The ignored live smoke test requires both explicit environment opt-ins and fresh human spending
permission; ordinary tests use synthetic fixtures and local listeners only.

Replicate asks for a 2-second queued/running poll interval, subject to the host's existing maximum
interval and retry/backoff policy. Creation sends `Cancel-After` using the host's
`RunLimits::deadline_ms` duration, rounded upward to whole seconds. Durations outside 5 seconds
to 24 hours are rejected before sending a prediction. Direct `Provider::submit` uses the usual
one-hour default. This is a server lifetime measured from prediction creation, queue included, whereas
the local deadline begins when the prediction starts running; they are separate clocks. Neither is proof of nonbilling.
Polling, restored handles, output downloads and cancellation never reset the server lifetime.
The local deadline still requests best-effort cancellation when a handle exists.

On successful completion, `metrics.predict_time` becomes optional `Usage.execution_ms`, rounded
to milliseconds. It measures execution rather than queue time, tokens or money. Missing or
malformed optional metrics remain unknown without discarding valid outputs; negative, nonfinite
or over-24-hour values are not retained. Failed/canceled predictions still report their failure,
without a completed-result usage record. Cost stays unknown. The engine retains this evidence
in result job settings, held results and resumed jobs; copying a cached result does not claim
another execution. Older records without it remain readable.

Contract checked 2026-10-24: [prediction deadlines](https://replicate.com/docs/topics/predictions/create-a-prediction)
and [HTTP API metrics](https://replicate.com/docs/reference/http).


## Gemini Images (`gemini-images` feature)

The existing host provider factory reads the `gemini` keychain account for `gemini-images`,
using the same readiness and routing path as other catalog adapters. Construction sends no
requests. The shipping RunHost resolves wired image assets for catalog editing.

GeminiImages uses the stateless Gemini Interactions REST API at the fixed Google origin, with store/background/stream false. Supported stable model IDs are gemini-nano-banana-2.1, gemini-3.1-flash-lite-image and gemini-3-pro-image. Vertex and retired Imagen endpoints are not implemented. The catalog offers generation and editing with up to fourteen ordered PNG/JPEG/WebP references. Lite is not optimized for multiple-reference or sequential editing. No masks, remote URLs, conversation state, search/tools, count, quality or output-format switches. Output is explicitly inline JPEG. Lite's wire image_size is `1K` per REST enum and guide, despite its model page's conflicting `1024px` prose. Other models offer 1K/2K/4K; the documented local ten-aspect subset is in the catalog.

Pass an API key as a Secret from the host's OS credential store, not a project field. The adapter uses x-goog-api-key as a secret header, generic User-Agent, no redirect following, and no automatic replay of uncertain paid requests. The local idempotency key is not a remote deduplication guarantee. A timeout, redirect, malformed response or cancellation after dispatch may still be billed. Poll has no resumable handle and cancel cannot confirm remote cancellation. Builtin browser transport explicitly refuses no-redirect requests; wasm compilation is supported with an audited host transport. Keys and prompts never appear in adapter diagnostics. A documented refusal (see "Submission certainty") releases the reservation, shows Google's own reason, and a rate limit is tried again after its wait.

Pricing is ByUsage USD, unknown rather than free; token counts do not become actual currency. Every finite budget cap, including zero, refuses an unknown paid registration before transport. An explicitly uncapped host may run. Missing or malformed optional usage never discards otherwise valid images; returned Usage.cost is None. Main can have no numeric ledger record when neither estimate nor actual cost is available; this provider does not repair that limitation or imply a zero bill.

The adapter preserves all final image/text blocks in order and validates the complete image collection before returning Completed. Unknown output types, URI-only output, corrupt later images and incomplete/nonterminal responses refuse rather than silently publish partial results. Thought summaries are bounded private metadata, not final output. Text-only output reports an actionable malformed/no-image result; the selected Interactions schema does not expose generateContent finishReason/safetyRatings, so arbitrary 403 or a text sentence is not guessed to be BlockedContent.

The shipping RunHost uses the session asset store to resolve graph Media assets through `queued_job_with_media`. Offline tests wire a stored reference into each of the Gemini, Seedream and OpenAI Images catalog cards, dispatch `run.quote`/`run.start`, and record the real adapter's complete result. A standalone `generate::provider_job` call without a media source still refuses media inputs; custom hosts must supply `provider_job_with_media` and preserve completed results when conversion refuses. These local fixtures establish wiring and contracts, not paid service availability or output quality.

Local lower-only limits: prompt 128,000 bytes / 32,000 characters; 15 inputs / 14 references; 8 MiB per input and 48 MiB total; 64 MiB request; 65 MiB response; 16 final images; 16 MiB per output and 48 MiB total. Structural limits are 64 steps / 256 content items, JSON depth 16 / 8,192 members / 16,384 values / 4,096 strings, 256 KiB metadata including 64 KiB text, and 64 MiB aggregate image base64. Images have an 8,192-pixel axis cap, 18,000,000 pixels per image and 36,000,000 pixels total. These shared image limits apply to references as well as outputs. The aggregate admits two largest documented 4K outputs with modest pixel headroom; every byte, count and pixel bound still applies. Any later invalid or excessive image refuses the whole collection. An original detailed 4800×3584 JPEG exceeding the old 8 MiB cap is retained byte for byte under the new default.

For Nano and Pro, requested 1K/2K/4K geometry is checked against lowered axis, per-image, two-image aggregate and JPEG pixel/orientation allowances before reference decoding or POST. This cannot predict the actual returned count or encoded byte length. Lite has no separately identified dimension table in the checked guide: its default envelope is supported, but lowering any geometry or codec allowance conservatively refuses before POST. Actual probe and full codec validation remain mandatory for every image; the 256 MiB codec setting reserves pixels and possible orientation copies, not all codec workspace.

The synchronous request allowance is 300 seconds, providing local service/body-transfer headroom for expensive work without automatically replaying it. This is not a measured service SLA, the engine's total RunLimits deadline, or proof that timeout/cancellation avoids billing. Catalog latency remains an approximate 120-second hint. The fixed request encoder uses a 4,096-byte stack buffer. The [updated phase worksheet](decisions/2026-10-22-paid-image-output-admission.md#resource-ownership) charges known JPEG input/metadata copies and keeps every phase below the existing 628 MiB logical envelope; it does not bound allocator capacities, codec-private workspace, transport internals, concurrent host owners or RSS.

Original synthetic fixtures run offline. The ignored native smoke requires NODECRAFT_LIVE_GEMINI_IMAGES=1 plus NODECRAFT_LIVE_GEMINI_IMAGES_ACKNOWLEDGE_COST=1 and explicit spending authorization; optional second paid edit additionally requires NODECRAFT_LIVE_GEMINI_IMAGES_EDIT=1. No live test is selected in CI. Current source has not been validated against a paid service call.

Contract checked 2026-10-18: [REST](https://ai.google.dev/api/interactions-api), [image guide](https://ai.google.dev/gemini-api/docs/image-generation), [Lite](https://ai.google.dev/gemini-api/docs/models/gemini-3.1-flash-lite-image), [Nano](https://ai.google.dev/gemini-api/docs/models/gemini-nano-banana-2.1), [Pro](https://ai.google.dev/gemini-api/docs/models/gemini-3-pro-image).
## Gemini Video (`gemini-video` feature)

`GeminiVideo` runs Gemini Omni Flash (`gemini-omni-1.1-flash`), Google's video model on the Gemini
API now that every Veo model there is shut down (Veo 3.1 on 2026-10-22). It uses the `gemini`
keychain account, like Gemini Images. Catalog model `gemini-video.omni-flash`:

- **Modes:** text to video; a first frame with an optional last frame; one to three subject
  references. Images are PNG or JPEG, at most 15 MiB each and 45 MiB together, sent inline. The
  prompt is required; there is no negative prompt, seed or duration (ask for timing in the
  prompt, e.g. `[0-3s] …`). The video comes with generated sound.
- **Options:** aspect ratio 16:9 (default) or 9:16; resolution 360p, 720p (default) or 1080p
  (upscaled). 4K, editing and extending a video, and video references are not offered yet.
- **Flow:** one synchronous `POST /v1beta/interactions` (store, background and stream false,
  `delivery: "uri"`; allowed up to 15 minutes) is the paid step and is never replayed. The reply
  names a Files API file, which is polled every 5 s with `GET /v1beta/files/{id}` until `ACTIVE`
  and downloaded from `files/{id}:download?alt=media` (redirects followed; the key is dropped on
  leaving Google's API origin). The video must sniff as MP4 and stay under 256 MiB. A reply that
  carries the video inline finishes at submit. Files expire on Google's side after two days and
  are not deleted by NodeCraft.
- **Cost:** no quote before the run: the clip's length is the model's choice. The result is
  charged by measured tokens at 1.50 USD per million input and 17.50 USD per million output
  tokens (about 0.10 USD a second of 720p). Finite budgets refuse by-usage models.
- **Not verified live:** whether a reply ever carries the video inline despite `uri` delivery,
  and the exact form of the file reference (both `files/<id>` and the full API URL are read). Run
  `NODECRAFT_LIVE_GEMINI_VIDEO=1 NODECRAFT_LIVE_GEMINI_VIDEO_ACKNOWLEDGE_COST=1 GEMINI_API_KEY=…
  cargo test -p nodecraft-providers --features http,gemini-video --test live_gemini_video --
  --ignored` with authorization to spend.

Contract checked 2026-10-22: [Omni guide](https://ai.google.dev/gemini-api/docs/omni),
[pricing](https://ai.google.dev/gemini-api/docs/pricing),
[deprecations](https://ai.google.dev/gemini-api/docs/deprecations).

## Kling (`kling` feature)

`Kling` (#19) drives Kling's task API at the fixed base `https://api-singapore.klingai.com`. Four
catalog models share it:

| Catalog model | Kling model | Modes | Options |
|---|---|---|---|
| `kling.v2_5_turbo` | `kling-v2-5-turbo` | text → video; start frame, optional end frame → video | 5 or 10 s, Standard or Professional, aspect ratio (text only) |
| `kling.v2_1_master` | `kling-v2-1-master` | text → video; start frame → video | 5 or 10 s, aspect ratio (text only) |
| `kling.v1_6` | `kling-v1-6` | text → video; start frame, optional end frame → video; 1–4 references → video | 5 or 10 s, Standard or Professional, prompt adherence 0–1, aspect ratio |
| `kling.image_v2_1` | `kling-v2-1` | text → one image | eight aspect ratios |

- **Key.** Store the access key and secret key joined by a colon (`ak:sk`), as Kling's developer
  console issues them; a single API key without a colon is sent as a bearer token as is. The pair signs an HS256 token for each request (issuer the access
  key, valid from five seconds ago for 30 minutes); the secret key never travels. A key with more
  than one colon, or an empty part, is refused before anything is sent.
- **Inputs.** Prompts and negative prompts are at most 2,500 characters. Images are PNG or JPEG
  whose bytes match their type, at most 10 MiB each and 40 MiB together, sent inline as base64. An
  end frame needs a start frame and Professional mode; references and frames don't mix. A start
  frame sets the clip's shape, so the aspect ratio isn't sent with one.
- **Flow.** One `POST /v1/videos/text2video`, `/v1/videos/image2video`,
  `/v1/videos/multi-image2video` or `/v1/images/generations` creates the task: the paid step,
  never replayed. Every create carries `external_task_id`, a BLAKE3 hash of the job's idempotency
  key. Kling documents it as unique within an account, but not what it does with a repeated one,
  so it is a reference for tracing a task, not a promise that a second create is free. The task is
  polled every 5 s at the same path
  plus its id; the result link is downloaded at once without the key (no redirects), must sniff as
  MP4 (video) or PNG, JPEG or WebP (image) and stay under 512 MiB. A failed download is retried on
  the next poll.
- **Errors.** Kling's business codes map to what a person can do: 1000–1004, 1100, 1103 and
  1304 a key or account problem, 1101/1102 the account balance, 1200–1202 the request, 1203 a
  task Kling doesn't know, 1300/1301 content policy, 1302 rate limits, 1303 and 5001 busy, 5000 a
  server error, 5002 a timeout, 1305 an IP address the account doesn't allow. A message that echoes the key or a signed token is withheld. Such
  a refusal of the create proves no task was made, unless it names an existing task; a server
  error or lost reply after a create says the task may have been billed.
- **Cost.** From Kling's price pages for [video](https://kling.ai/document-api/pricing/base/video)
  and [images](https://kling.ai/document-api/pricing/base/image), read 2026-12-22: Kling 2.5 Turbo is
  0.042 USD a second in Standard mode and 0.07 USD in Professional, Kling Image 2.1 is 0.014 USD an
  image. Prepaid packs can be cheaper, so quotes say "up to". Kling 2.1 Master and Kling 1.6 are no
  longer listed there: they stay by usage, with no price before the run, and finite budgets refuse
  them.
- **Reported units.** A finished task's `final_unit_deduction` ("the deduction units of task") is kept
  with its result as billable units. What a unit costs depends on the package bought, and the
  balance deduction beside it names no currency, so the charge stays the estimate.
- **Cancel.** Kling has no cancel endpoint; a task runs to the end and is billed.
- **Not verified live.** The official docs refuse scripted reads; the contract follows the
  public mirrors linked below. Open: whether Kling 2.5 Turbo text to video takes Standard mode
  (the default), whether a plain API key is accepted, and the code for a repeated
  `external_task_id`. Run `NODECRAFT_LIVE_KLING=1 NODECRAFT_LIVE_KLING_ACKNOWLEDGE_COST=1
  KLING_API_KEY=… cargo test -p nodecraft-providers --features http,kling --test live_kling --
  --ignored` with authorization to spend.

Contract checked 2026-10-23: [Kling developer docs](https://app.klingai.com/global/dev/document-api),
[AI SDK Kling provider](https://ai-sdk.dev/providers/ai-sdk-providers/klingai).

## fal.ai queue models

Ideogram V3 (#34) reuses this adapter and the `fal` keychain account: select
**Ideogram V3 Balanced (fal)** on an Image card. `fal.ideogram-v3` sends one image request,
fixed to Balanced rendering, with a prompt, optional negative prompt, six size presets,
four styles, MagicPrompt and an optional seed (0–2,147,483,647). The dated estimate is
0.06 USD per call, checked on 2026-10-27 against [fal pricing](https://fal.ai/models/fal-ai/ideogram/v3)
and its [HTTP schema](https://fal.ai/models/fal-ai/ideogram/v3/api). The alias is live;
the estimate is separate from any observed invoice. Other rendering speeds, multiple images,
reference/edit inputs and custom palettes are not exposed by this entry.

Ideogram uses the existing queue resume/cancel flow and no-redirect authentication. Its
generic file result may omit dimensions; downloaded PNG/JPEG/WebP bytes are probed and
decoded within the existing 16 MiB and 4,096-pixel bounds. No incomplete image is imported.
The opt-in ignored smoke test needs `NODECRAFT_LIVE_IDEOGRAM=1` and `FAL_KEY` and spends
one Balanced call; offline fixtures require neither. Direct Ideogram credentials are not used.

The optional `fal` feature supports explicit live aliases, checked against official HTTP
schemas on 2026-10-18 (the two Wan image and speech aliases and the two style models on
2026-10-21, Bria on 2026-10-22): `fal-ai/flux/schnell`, `fal-ai/wan/v2.2-a14b/text-to-video`,
`fal-ai/wan/v2.2-a14b/image-to-video`, `fal-ai/wan/v2.2-14b/speech-to-video`,
`fal-ai/kokoro/american-english`, `fal-ai/trellis-2`, `fal-ai/esrgan`,
`fal-ai/flux-lora-fast-training`, `fal-ai/flux-lora` and `fal-ai/bria/background/remove`. These names are not
immutable weight versions; upstream schema/model availability can change. Hosts inject a Secret
and HTTP transport. The adapter never reads credentials, project keys or live-test variables.
The existing host provider factory reads the `fal` keychain account and constructs the adapter
off the UI thread, following the same readiness/routing path as other catalog providers.
The offline Bria fixture below exercises the shipping RunHost and stored-image resolver with this adapter; it does not call fal.

FLUX requests 512–1024 dimensions in multiples of 64, one to four PNG outputs, one to four steps
and optional u32 seed. Wan selects 480p/16fps, 17–81 frames and three aspect ratios, explicitly
turning interpolation off. Wan image to video takes a `first_frame` (`image_url`) and an
optional `last_frame` (`end_image_url`), 17–161 frames, 480p/580p/720p and an aspect ratio that
defaults to following the frame, again without interpolation. Wan speech to video takes a
`portrait` (`image_url`) and up to 7.5 s of `speech` (`audio_url`; its header must sniff as one
of NodeCraft's accepted WAV, MP3, Ogg or M4A and match its declared type), 40–120 frames in multiples of 4 and the same resolutions; whether its MP4 carries
the speech track is not yet verified by a live run. Inputs are 1 MiB and 1024 px each; a request
is at most 4 MiB after base64. A clip from any Wan model declared `application/octet-stream`
counts as undeclared and is still sniffed as MP4 (#607). Kokoro selects af_heart/am_adam and speed 0.5–2.0, returning WAV.
Trellis selects resolution 512 and one inline image, returning GLB2. ESRGAN selects scale2,
RealESRGAN_x4plus, face=false and PNG. Advanced/unknown parameters and extra roles refuse
before HTTP. Image-to-3D/upscale input contracts are direct-adapter capabilities; their engine
fixtures use an explicitly test-only immutable asset resolver. Those older fixtures do not prove
shipping input resolution; the separate Bria fixture exercises the shipping resolver.

Bria background removal (#749) exposes `fal.bria-rmbg` with mode `remove-background`,
one required `image` input and one PNG output. Its image-only estimate is 0.018 USD per call,
checked 2026-10-22 against [official pricing](https://fal.ai/models/fal-ai/bria/background/remove)
and the [HTTP schema](https://fal.ai/models/fal-ai/bria/background/remove/api). The request
contains only `image_url` and `sync_mode=false`. Prompts are refused: the provider prices
guided removal separately at 0.03 USD. The existing 1 MiB / 1024 px input limit applies,
and the expected output geometry is checked against configured limits before paid dispatch.
The result must be one complete PNG with the input dimensions; transparent pixels are retained.
Inputs requiring an EXIF rotation or reflection are refused before codecs, encoding or paid
dispatch: apply the orientation and save the upright image first. The service's EXIF policy is
unverified. The first opt-in live check must confirm that this endpoint preserves input dimensions
without resizing or padding; the exact-size rule is a conservative offline contract.
Offline fixtures cover the catalog-generated card, the 0.018 USD quote and explicit consent,
the real adapter behind RunHost, stored input resolution and importing the distinct PNG result.
No live availability or invoice is claimed. The dedicated Image Tool menu is tracked separately
by #740; this addition supplies the catalog mode and execution path without depending on that PR.

FLUX, the Wan models and Kokoro are quoted at the most they can cost ("up to"), from the unit prices
on fal's model pages, read 2026-12-22:

| Model | fal bills | The quote counts |
|---|---|---|
| FLUX Schnell | 0.003 USD per megapixel, rounded up | megapixels of 1,000,000 pixels, per image |
| FLUX with a style | 0.035 USD per megapixel, rounded up | the same |
| Wan 2.2 text to video | 0.04 USD per video second (480p) | started seconds at 16 frames a second |
| Wan 2.2 image to video | 0.04, 0.06 or 0.08 USD per video second at 480p, 580p, 720p | the same |
| Wan 2.2 speech to video | 0.10, 0.15 or 0.20 USD per video second at 480p, 580p, 720p | the same |
| Kokoro | 0.02 USD per 1,000 characters | the prompt's UTF-8 bytes, once it is known |

ESRGAN bills 0.00111 USD per compute second and nobody publishes how long an image takes, so it
stays ByUsage USD: unknown is not zero/free. Every finite budget cap refuses an unknown paid quote before invocation; an uncapped
host still needs actual
run.quote/run.start partial-price consent. Trellis512 has a dated 0.25 USD per-call estimate,
verified from the [official endpoint](https://fal.ai/models/fal-ai/trellis-2/api?platform=http).
Absent monetary usage never becomes a provider-observed invoice: existing runner estimate
fallback is separate. Unknown-price completions may have no numeric money row, not free work.

Trained styles (#167): `fal-ai/flux-lora-fast-training` takes 4 to 12 `images` (each like any
fal input image, 12 MiB together), packs them uncompressed into one zip sent as an
`images_data_url` data URI (a request is at most 17 MiB), and sends `steps` (1–5000),
`is_style=true`, `create_masks=false` and the optional one-line `trigger_word`, which the job
handle keeps. Its result is never downloaded: `diffusers_lora_file.url` must be a plain `https`
link on `fal.media`, and the adapter returns a style descriptor naming it (provider `fal`, family
`flux-1`). `fal-ai/flux-lora` takes a `prompt` and one `style`, sends it as
`loras=[{path, scale}]` with `lora_scale` 0–2, `guidance_scale` 1–20 and 1–50 steps, and puts the
trigger word before a prompt that doesn't already contain it. It accepts only descriptors fal's
trainer made for `flux-1` whose weights are on `fal.media`; any other is refused before the
request. The trainer is priced 2 USD per 1000 steps (dated 2026-10-21); FLUX with a style is
quoted per megapixel (see above). Two things are not yet verified by a live run: whether fal accepts a data-URI zip
for training (fal's file-input documentation says "You can pass a Base64 data URI as a file input",
but not for this trainer's archive in particular), and whether every trained weights link is a plain `fal.media` link. A link on
another host or with a query is refused after the training was paid for, and nothing is kept.

Billable units (#437): fal may send `X-Fal-Billable-Units`, documented only as the "billing units
charged for this request" ([response headers](https://fal.ai/docs/documentation/model-apis/common-parameters#response-headers),
checked 2026-10-21); what a unit costs depends on the model's pricing. NodeCraft reads it from the
authenticated result fetch on the queue origin only, never from receipts, status polls or CDN
downloads. It must appear once and be a plain decimal of at most a billion with at most six
decimal places (surrounding spaces and tabs allowed). Absent, repeated, oversized or malformed,
it is left out and the result is kept. Accepted, it is recorded as `billable_units` on the job's
settings in the result's history entry (`nodecraft_types::BillableUnits`, a decimal string),
qualified by that entry's provider and model. It is observed units, never observed money: it
does not replace the unknown-price consent count, settle a charge or fill the usage log. In the
browser the header is only visible if fal exposes it to scripts (`Access-Control-Expose-Headers`);
when it does not, it reads as absent.

Accepted receipts publish a versioned handle before polling, even for already-completed work.
Persist it to resume after restart without another create. Model-specific operation roots are
explicitly allowlisted: FLUX uses fal-ai/flux, Wan fal-ai/wan, Kokoro fal-ai/kokoro, Trellis and
ESRGAN their complete model names, and Bria fal-ai/bria. Request IDs are one ASCII alphanumeric/hyphen/underscore
segment, up to 128 bytes; percent escapes, slashes, dots and URL normalization aliases refuse.
Only FLUX additionally accepts the full-root status/result(/response)/cancel family printed
in the [generic queue contract](https://fal.ai/docs/documentation/model-apis/inference/queue).
Families cannot be mixed. Normal handles use admitted returned routes. Separately, a complete
bounded receipt with a safe request ID permits exactly one cleanup PUT on the canonical local
model-root `/cancel` URL if later route or metadata admission refuses. Rejected returned URLs
never gain authority. The original failure reports the safe ID and actual cleanup disposition;
malformed, duplicate, secret-bearing or missing identities permit no cleanup. These route
families compose official model HTTP roots and the generic contract, not observed paid receipts.

No ambiguous create is automatically replayed. X-Fal-No-Retry and disabled fallback are sent,
but these headers and local idempotency keys do not establish remote billing deduplication.
NodeCraft treats only the matching HTTP/body pairs 200/OK (removed while queued), 202/CANCELLATION_REQUESTED,
400/ALREADY_COMPLETED and 404/NOT_FOUND as successful best-effort cancel dispositions. Malformed,
contradictory, authentication and server replies remain errors. This is an explicit NodeCraft
policy: fal's SDK documents raising on 400/404. None of them says how the job ended, so its status is
read afterwards, and a result that is there is kept. No disposition establishes nonbilling proof. Local poll/result/download/validation failures retain an accepted handle and unfinished
run ownership; only validated remote terminal failure ends that generation. A retained handle
cannot guarantee remote CDN retention: expired outputs can remain lost without paid replay.
No partial Completed is published after a later output fails validation.

API and CDN requests use the explicit no-redirect transport operation. Queue origin alone gets
auth; output requests carry none. CDN URLs must be HTTPS fal.media or DNS-label subdomains,
without credentials/explicit ports/fragments; bounded signed queries stay opaque and out of
errors. A finished FLUX job lists which pictures fal's safety filter blacked out
(`has_nsfw_concepts`): those are dropped, and when none is left the job ends as blocked content
instead of handing over black pictures. A list that is missing or doesn't match the pictures is
ignored, so a paid picture is never lost over it. A download that fails is retried on the next poll,
which costs nothing. Other storage hosts refuse safely. Builtin browser transport refuses no-redirect
before fetch; successful wasm compilation does not imply browser fal networking support.

Operation limits are lower-only: one PNG/JPEG/WebP input at most 1 MiB / 1024²; aggregate text and
parameter strings 16 KiB; serialized request 2 MiB; API body 2 MiB; metadata 256 KiB; JSON depth 32 and
4096 items. Four output files maximum, 16 MiB each / 48 MiB total, except one Luma Ray clip may use
256 MiB for both the file and total download; image axes 4096 and aggregate
16,777,216 pixels. Every descriptor is admitted before downloads; actual HTTP body caps shrink
with remaining aggregate capacity. Full image codecs and actual geometry are checked; WAV,
MP4 and GLB2 receive bounded container-envelope validation, not complete audio/video/mesh codec
or playback validation. Media names/MIME alone never validate bytes. All returned files survive
in order on success. Asset/graph conversion quotas can still refuse with original paid
CompletionDelivery retained by the host; adapter errors before Completed retain only the
accepted remote handle, not a hidden partial-file cache.

Known logical-payload worksheet (MiB), with phase overlap rather than a sum across all phases:

| Phase | Known payload owners | MiB |
|---|---|---:|
| Input inspection | Inspection 2 + combined decoded/orientation rasters 128 + scratch 1 | 131 |
| Request/receipt | URI, request, native request clone, API reply, metadata and scratch | 12 |
| Result metadata | Bounded descriptors and parsing payload | 6 |
| Image download validation | Validation 2 + metadata 1 + API reply 2 + outputs 48 + Vec-to-Arc live-byte overlap 16 + combined rasters 128 + scratch 1 | 198 |

A separate container/admin payload allowance of 4 gives a 202 MiB image-path logical-payload worksheet,
not an allocation or RSS ceiling. HTTP body **length** is bounded; transport `Vec` capacity may
exceed that length through allocator growth and is additional, including its overlap with Arc
conversion. The adapter must not reject already-paid valid bytes merely because capacity grew.
Pixel/orientation objects drop before the next codec/encoder phase; 16-bit PNG and orientation
are included in known raster owners. Existing media preflight uses decoder.total_bytes plus an
orientation copy against 128 MiB; most codecs ignore their private allocation limit.
Codec-private workspace, spare transport capacity, allocator overhead, transport/TLS/kernel
buffering, caller graph/history and concurrent jobs are outside this worksheet.

Ray instead admits one MP4 body up to 256 MiB and a possible 256 MiB Vec-to-Arc live-byte
overlap. Its container-envelope check does not allocate image codec rasters. These payloads
replace the image download/codec owners above; the 202 MiB image worksheet is not a Ray cap.

HTTP errors preserve optional integer Retry-After seconds only when checked conversion fits
within one hour. Optional `X-Fal-Billable-Units` evidence is tracked in #437; it is not tokens or
money and is not invented as Usage cost.

Unit/engine/native tests use synthetic official-shape JSON and originally authored small media,
not authenticated receipts or paid output. The ignored live test requires fresh human spending
authorization, explicit --ignored, NODECRAFT_LIVE_FAL=1 and
NODECRAFT_LIVE_FAL_ACKNOWLEDGE_COST=1 BEFORE reading test-only FAL_KEY. It requests one small
FLUX image; normal CI never runs it. No paid call was used for adapter validation.
## Seedream bounds and billing

The optional `seedream` adapter uses the fixed BytePlus ModelArk image generation endpoint.
The catalog quotes **0.04 USD for one requested output** (estimate, not an actual billing receipt),
verified 2026-10-18 against [current official pricing](https://docs.byteplus.com/en/docs/modelark/model-pricing?redirect=1).
The [official image API](https://docs.byteplus.com/en/docs/modelark/image-generation-api?redirect=1)
supports generation and ordered reference editing. This adapter requests one nonstreaming base64
JPEG, with watermark **always enabled**; there is no option to disable it. Sequential batches
and newer 5.0 controls are unsupported. Keys belong in the host keychain, never project or error
text. Constructing an adapter does not read credentials.

Up to **14 ordered reference occurrences**, including duplicates, are supported subject to all
input limits: PNG/JPEG/WebP, 8 MiB each, 48 MiB combined, 16,777,216 pixels per image and
**32,000,000 pixels combined**. Fourteen 2048×2048 references exceed the combined pixel limit and
are refused locally. Both input dimensions must exceed 14 and aspect ratio must not exceed 16.
The prompt limit is 128,000 bytes and 32,000 characters. Output is one JPEG up to 8 MiB,
16,777,216 pixels and ratio 16; the derived 16,384-axis limit admits wide 4K shapes. Request,
response and metadata limits are 64 MiB, 13 MiB and 256 KiB. Limits can only be lowered; lowered
output geometry that cannot admit server-selected shapes refuses before sending.

All references are probed before sequential full decoding, and decoded pixels are dropped before
encoding. Local validation/encoding refusals carry affirmative nonacceptance and release budget
reservations. Immediately before invoking transport, delivery becomes uncertain: lost replies,
server errors, cancellation/deadlines and malformed paid responses can still incur cost. Only a
refusal from ModelArk's error table, with its error code, proves otherwise. There is
no documented submit deduplication or resumable handle, so automatic paid replay is disabled.

Response admission deliberately requires the exact dated model ID and exactly one complete JPEG
with no bytes after EOI. The response `size` field is advisory: missing, malformed, duplicated or
mismatched metadata does not discard an otherwise valid paid JPEG. Geometry, aspect ratio and
pixel limits are checked against the actual JPEG bytes before full decoding. Model aliases,
corrupt images or trailing data still refuse; such refusals after sending may still be billed.
Malformed optional usage preserves an otherwise valid image
with unknown usage; token counts and catalog estimates never become fabricated actual charges.
The [logical memory worksheet](decisions/2026-10-18-seedream-local-delivery-and-resource-limits.md)
records phase owners and exclusions; codec workspace and process RSS are not universally bounded.

All HTTP uses the explicit no-redirect contract, with no fallback. Browser Reqwest refuses it, so
wasm needs an audited host transport. The adapter does not follow/download result URLs. The
shipping RunHost resolves wired assets for catalog editing; the offline real-adapter regression
records a complete JPEG even when the response omits advisory size. Custom hosts retain Completed
if output routing/conversion refuses it.

The ignored live test requires NODECRAFT_LIVE_SEEDREAM=1,
NODECRAFT_LIVE_SEEDREAM_ACKNOWLEDGE_COST=1 and ARK_API_KEY, plus separate explicit human spending
authorization. It never runs in CI; ordinary contracts use authored fixtures and local HTTP.

## Seedance video tasks

The optional `seedance` adapter (feature `seedance`, #18) creates video tasks on BytePlus
ModelArk at the fixed endpoint
`https://ark.ap-southeast.bytepluses.com/api/v3/contents/generations/tasks`, with the same API
key as Seedream. Four dated models appear on the Generate video card:

| Catalog model | Model | Length | Resolutions | References | Quote per second (720p) |
|---|---|---|---|---|---|
| `seedance.2-5` | `dreamina-seedance-2-5-260628` | 4–30 s | 480p, 720p, 1080p | up to 30 | 0.232577 USD |
| `seedance.2-0` | `dreamina-seedance-2-0-260128` | 4–15 s | 480p, 720p, 1080p, 4K | up to 9 | 0.152153 USD |
| `seedance.2-0-fast` | `dreamina-seedance-2-0-fast-260128` | 4–15 s | 480p, 720p | up to 9 | 0.121723 USD |
| `seedance.2-0-mini` | `dreamina-seedance-2-0-mini-260615` | 4–15 s | 480p, 720p | up to 9 | 0.076077 USD |

Each model takes a prompt (up to 8,000 characters) and either a first frame, optionally with a
last frame, or reference images; never frames and references together. Images are PNG, JPEG or
WebP whose bytes match their type, under 30 MB each and 45 MiB together, 300 to 6,000 pixels a
side and at most 2.5 times as wide as tall (or tall as wide). They are sent inline as data URLs.
The settings are resolution (default 720p), aspect ratio (`adaptive`, the default, or one of
16:9, 4:3, 1:1, 3:4, 9:16, 21:9), duration (default 5 s), sound (default on) and an optional seed
(0–2,147,483,647). Every one is sent explicitly, with `watermark` off, so nothing is left to the
model's defaults. Seedance 2.5 keeps a first frame's own shape, so with a frame it needs the
adaptive ratio. Anything else is refused before a request is sent.

**Price.** BytePlus bills a finished video by its tokens: width × height × 24 × seconds / 1024,
at a rate per million tokens (pricing page checked 2026-10-23: 2.5 at 10.7 USD, 11.7 at 1080p;
2.0 at 7.0, 7.7 at 1080p and 4.0 at 4K; Fast 5.6; Mini 3.5). The quote is that formula at each
resolution's largest listed output size, so it is an upper bound per second: a square clip has
fewer pixels and costs less. An adaptive clip follows its frame or the prompt, and the quote
assumes it is no larger than the listed sizes. The finished task's `completion_tokens` are
recorded with the result as evidence; the recorded cost is the quote. A failed task isn't billed.

**Submission.** Creating the task is the paid step. ModelArk has no idempotency key, so a create
is never replayed automatically. A reply at one of the statuses ModelArk's error table documents
for a refused request (400, 401, 403, 404 or 429) with an error code proves no task was created
and releases the reservation; a 5xx, a lost reply or an unreadable body may hide a created task,
and the error says it may be billed when it succeeds. Error codes map onto the shared kinds:
content-safety codes (`…SensitiveContentDetected…`) to blocked content, authentication and
activation codes (including `ModelNotOpen`) to auth, overdue accounts and a spending limit
(`SetLimitExceeded`) to budget, `ServerOverloaded` to busy. Messages are cut short and withheld if
they echo the key.

**Polling and results.** The task is polled every five seconds. A finished task names a
pre-signed link valid for 24 hours, which is downloaded **without the key** from public `https`
hosts only; the download must be an MP4 of at most 512 MiB. A failed download is retryable: the
next poll reads the link again, so a billed video is never given up on one failed fetch.

**Cancelling.** ModelArk cancels a queued task when it is deleted, but deleting a finished task
erases its record and with it a billed video's link, and a running task can't be stopped. So the
adapter reads the task first and deletes it only while it is queued; a running task is left to
finish (and is billed only if it succeeds). A task that starts between the read and the delete is
refused by ModelArk and keeps running.

Not offered: video and audio references (ModelArk takes them only as public links), draft mode
and the Seedance 1.x models. Seedance is native only: results are fetched with no-redirect
requests, which the builtin browser transport refuses.

**Not verified live yet:** the price formula's output sizes for `adaptive` clips, and that the
listed rates apply to the API as billed.

The ignored live test requires `NODECRAFT_LIVE_SEEDANCE=1`,
`NODECRAFT_LIVE_SEEDANCE_ACKNOWLEDGE_COST=1` and `ARK_API_KEY`, plus separate explicit human
spending authorization (Seedance 2.0 Mini, 480p, 4 s: at most about 0.15 USD). It never runs in CI:

```sh
NODECRAFT_LIVE_SEEDANCE=1 NODECRAFT_LIVE_SEEDANCE_ACKNOWLEDGE_COST=1 ARK_API_KEY=… \
  cargo test -p nodecraft-providers --features http,seedance --test live_seedance -- --ignored
```

## Hunyuan3D through fal

Issue #42 reuses the `fal` runtime and stored fal key for Tencent Hunyuan3D V3 cloud models.
Pick a **Hunyuan3D V3** model on a **Generate 3D** card. Tencent SecretId/SecretKey credentials
do not authenticate to fal. Native HTTP supports these requests; the builtin browser transport
refuses the required no-redirect operation before fetch. The library and catalog build for
WebAssembly and can use an audited host transport that supplies that guarantee.

Public contracts and prices checked **2026-10-27**:

| Model | Contract | Required inputs |
| --- | --- | --- |
| `fal.hunyuan3d-v3` | [Text to 3D](https://fal.ai/models/fal-ai/hunyuan3d-v3/text-to-3d/api) | One `prompt`, up to 1024 characters |
| `fal.hunyuan3d-v3-image` | [Photo to 3D](https://fal.ai/models/fal-ai/hunyuan3d-v3/image-to-3d/api) | One `image`; no prompt |
| `fal.hunyuan3d-v3-sketch` | [Sketch to 3D](https://fal.ai/models/fal-ai/hunyuan3d-v3/sketch-to-3d/api) | One `image` interpreted as a sketch, and a `prompt` up to 1024 characters |

All three return one GLB. Photo and sketch inputs are verified PNG/JPEG/WebP, at most 1 MiB
and 1024 pixels per axis, sent inline only after the complete escaped/base64 request fits the
4 MiB cap. Sketches require at least 128 pixels on each axis, checked before any paid request.
Empty/duplicate roles, unsupported fields and malformed images refuse before a paid
request. Safety stays on, and the provider's standard **500K face target** is retained without
requesting a custom count.

The mesh preset includes every offered price-changing setting. Current fal rates for
[text](https://fal.ai/models/fal-ai/hunyuan3d-v3/text-to-3d),
[photo](https://fal.ai/models/fal-ai/hunyuan3d-v3/image-to-3d), and
[sketch](https://fal.ai/models/fal-ai/hunyuan3d-v3/sketch-to-3d) generation are **$0.375 Normal**,
**$0.45 LowPoly**, **$0.225 Geometry**, plus **$0.15 for PBR**. Text/photo models offer textured,
PBR, low-poly triangles/quads with or without PBR, and geometry-only presets. Sketch offers
textured/PBR only: its API has no generation-type or polygon-type inputs. These are per-call
estimates, not provider-reported invoices. Custom face counts and multi-view images, which
add further fees, are outside this integration and are never silently sent or ignored.

Saved handles resume the same fal task without paying for another create. Ambiguous creates
never replay; terminal failures retain possibly billed reservations. Cancellation does not
promise a refund. Result downloads use fal storage without the key and never follow redirects.
Only `model_glb` is consumed; unrequested thumbnails and alternate-format links are not fetched.

Each GLB has a **256 MiB per-file/aggregate cap**, also on resume, so the documented 60+ MiB
examples fit. Existing packed-GLB checks refuse external resource URIs. Mesh decoding keeps its
256 MiB input, four-million vertex/triangle, depth and texture limits. Other fal aliases retain
their earlier quotas. A returned model using an unsupported decoder extension can remain in
history while its viewer reports that it cannot be read.

Offline contract, RunHost and GPU picker tests cover prices, typed/viewable GLB outputs,
failure accounting, saved tasks and a valid result larger than the old cap. Live provider
output has not been verified. The ignored `hunyuan42_live_smoke` needs
`NODECRAFT_LIVE_HUNYUAN=1`, `NODECRAFT_LIVE_HUNYUAN_ACKNOWLEDGE_COST=1` and `FAL_KEY`, plus explicit
spending authorization; it requests one Geometry model for about **$0.225** and never runs in CI.

## Tripo 3D tasks

The optional `tripo` adapter drives [version 3 of Tripo's API](https://developers.tripo3d.ai/en/docs)
at the fixed base `https://openapi.tripo3d.ai/v3` (Tripo takes no custom base URL in NodeCraft).
Three catalog models share it, one per task type, and appear on the **Generate 3D** card
(`generation.mesh`, which also offers fal's Trellis):

| Catalog model | Endpoint | Inputs |
|---|---|---|
| `tripo.text-to-3d` | `generation/text-to-model` | a prompt (1–1,024 characters), optional negative prompt (255) |
| `tripo.image-to-3d` | `generation/image-to-model` | one image |
| `tripo.multiview-to-3d` | `generation/multiview-to-model` | a front view plus one to three of left, back, right |

The **model version** sets the price of a task and the most triangles its face limit can ask for:

| Version | Text | Image, multiview | Face limit |
|---|---|---|---|
| v3.5 (`v3.5-20261108`), the default | 0.40 USD | 0.40 USD | 2,000,000 |
| v3.1 (`v3.1-20260211`) | 0.20 USD | 0.30 USD | 1,500,000 |
| v3.0 (`v3.0-20250812`) | 0.20 USD | 0.30 USD | 1,000,000 |
| P2, low poly (`P2-20260801`) | 1.10 USD | 1.10 USD | 50,000 |
| P1, low poly (`P1-20260311`) | 0.40 USD | 0.50 USD | 20,000 |

v3.5 is the version Tripo [recommends](https://developers.tripo3d.ai/en/docs/models-and-versions).
Prices were read on 2026-12-23 from Tripo's [pricing page](https://developers.tripo3d.ai/en/pricing)
(1 credit = 0.01 USD); v3.0 isn't in the page's table, only in its price calculator. They cover a
textured PBR model at standard quality, so the adapter always sends `texture` and `pbr` as true and
exposes no other setting that changes the price (detailed textures or geometry, quad meshes, smart
low-poly). They are estimates: a finished task is charged the `credits_consumed` its
[status](https://developers.tripo3d.ai/en/docs/task-query) names, at
[0.01 USD each](https://developers.tripo3d.ai/en/docs/billing), or the estimate when it names none.
The amount of a queued or running task is only reserved, and is ignored. A face limit over the chosen
version's is refused on the card and in the quote, so before anything upstream of it is paid for; the
adapter checks it once more before sending.

**v2.5 is gone.** Tripo switched `v2.5-20250123` off on 2026-12-01 and refuses it. A card saved with
it opens as it was, says so, and can't run; **Update card** (`node.migrate`) gives it v3.1, which
costs what v2.5 was estimated at. Models made before the change, with v2.5 or another version, stay
current and keep feeding other cards. See the [decision](decisions/2026-12-23-tripo-api-v3.md).

**Tasks from before version 3.** The saved handle says which API a task belongs to: `{"v": 2, "api":
"v3", "type": …}`, or `{"v": 1, "type": …}` from an older NodeCraft. Those are followed on version 2
(`https://api.tripo3d.ai/v2/openapi/task/…`), with its field names (`consumed_credit`, `pbr_model`),
to their result. Following sends nothing, so no task is created or charged a second time. Nothing is
created on version 2.

Images (PNG, JPEG or WebP whose bytes match their type, at most 20 MB each) are uploaded first;
each upload returns a token and creates no task, so a failed upload is a proved non-acceptance.
The task request comes next and is the paid step: from then on a lost reply may have billed, and
there is no idempotency key, so a submit is never retried automatically. The exceptions are the
refusals in Tripo's [error table](https://developers.tripo3d.ai/en/docs/error-handling) that happen
before a task exists, each at its documented status and only when the reply names no task:

| Status | Codes | What the person reads |
|---|---|---|
| 400 | `1003`, `1004`, `2002`, `2003`, `2004` (a request or file it can't use) | Tripo's reason |
| 400 | `2008` (content policy) | change the prompt or the image |
| 400 | `2015` (a version it switched off) | choose another model version on the card |
| 401 | `2`, `1002` (the key) | Tripo's reason |
| 403 | `2010` (too little credit "to create this task") | add credits at Tripo |
| 404 | `4001` (no such address) | Tripo's reason |
| 429 | `1007`, `2000` (rate and task limits) | retried with back-off |

They release the reservation (#631). Every other failure of the create, a 5xx included, keeps it.
Polling is every three seconds and reports the percentage when Tripo gives one. A state that is
neither success nor failure (`unknown`, or a new one) keeps the task waiting as long as any job may.
A failed task shows Tripo's `error_message`; its `error_code` has other numbers than the table above
and is not read. Tripo documents no way to cancel a task, so cancelling a run stops waiting but not
the task.

A finished task names a short-lived result link. The adapter downloads it at once, **without the
key**, from public `https` hosts only (no IP literals, single-label or internal names such as
`*.internal` or `*.local`, ports or credentials in the link). A failed download is retryable: the
next poll hands out a fresh link, so an expired one never loses a billed model, and its message says
the task isn't bought again. Tripo deletes the files
[7 days after the task](https://developers.tripo3d.ai/en/blog/asset-retention-policy): a task
followed later than that ends with a message that says so, and stays charged. The download must be a
whole glTF 2.0 binary (`glTF` magic, version 2, length matching) of at most 256 MiB; anything else is
refused as malformed, and since the task already ran it may still have been billed. Error replies map
Tripo's codes onto the shared kinds (auth, rate limit and quota with `Retry-After`, content
policy, credit, input errors, server); their messages are cut short and withheld if they echo
the key. Limits can only be lowered.

The multiview task needs the front view and at least one other; the card accepts a front view
alone and the adapter refuses it before anything is uploaded. Tripo is native only: the adapter
fetches results with no-redirect requests, which the builtin browser transport refuses.

**Nothing of version 3 has been verified live yet:** the adapter and its fixtures follow Tripo's
documentation.

**Not verified live yet:** the model files Tripo returns are expected to be plain GLBs. A GLB that
needs an extension the mesh decoder doesn't read (meshopt or Draco compression, say) still
lands in the card's history, but its viewer and the 3D captures report it can't be read.

The ignored live test requires `NODECRAFT_LIVE_TRIPO=1`, `NODECRAFT_LIVE_TRIPO_ACKNOWLEDGE_COST=1`
and `TRIPO_API_KEY`, plus separate explicit human spending authorization (about 0.20 USD). It
never runs in CI:

```sh
NODECRAFT_LIVE_TRIPO=1 NODECRAFT_LIVE_TRIPO_ACKNOWLEDGE_COST=1 TRIPO_API_KEY=… \
  cargo test -p nodecraft-providers --features http,tripo --test live_tripo -- --ignored
```

## Meshy 3D tasks

The optional `meshy` adapter drives the [Meshy API](https://docs.meshy.ai/en/api) at the fixed base
`https://api.meshy.ai/openapi` (Text to 3D on `v2`, the other tasks on `v1`). Six catalog models
share it and appear on the **Generate 3D** card:

| Catalog model | Task | Inputs | Estimate |
|---|---|---|---|
| `meshy.text-to-3d` | `text-to-3d` (preview) | a prompt (1–800 characters) | 0.40 USD |
| `meshy.image-to-3d` | `image-to-3d` | one image | 0.60 USD |
| `meshy.multi-image-to-3d` | `multi-image-to-3d` | a front view plus up to three of left, back, right | 0.60 USD |
| `meshy.retexture` | `retexture` | a wired GLB model and a prompt | 0.20 USD |
| `meshy.retexture-image` | `retexture` | a wired GLB model and a style image | 0.20 USD |
| `meshy.remesh` | `remesh` | a wired GLB model | 0.10 USD |

Estimates were verified 2026-10-21 at 0.02 USD a credit (the Pro plan's rate; other plans pay a
little more or less per credit) and are per task, not actual charges. The credits a finished task
says it used ([`consumed_credits`](https://docs.meshy.ai/en/api/text-to-3d)) are kept with its result
as billable units; the charge stays the estimate, since a credit has no one price. The adapter fixes
everything that changes the price: Text to 3D asks for the untextured preview stage (20 credits);
image and multi-image ask for textured PBR models with 2K textures (30 credits); retexture paints
2K PBR textures (10 credits); remesh is 5. The settings it exposes are the model (Meshy 6 or 7.1,
the same price; `latest` or Meshy 6 for retexture), a pose (A or T) for generation, keeping the
model's UVs when retexturing, and remesh topology (triangles or quads) and target face count
(100–300,000).

Every input travels inline in the one task request as a data URI: images (PNG, JPEG or WebP whose
bytes match their type, at most 15 MiB each before encoding, inside Meshy's 20 MB cap) and models
(a whole glTF 2.0 binary of at most 64 MiB; convert other 3D formats to GLB first). The task
request is the paid step: a lost reply may have billed and Meshy takes no idempotency key, so a
submit is never retried automatically. Polling is every three seconds and reports Meshy's queue
position and percentage. A task can't be cancelled: Meshy's delete erases the task and its
models without a documented refund, so cancelling says the task runs to the end and is billed.

A finished task's GLB link is downloaded **without the key**, from public `https` hosts only,
with the same checks as Tripo's (no IP literals, internal names, ports or credentials; a whole
glTF 2.0 binary of at most 256 MiB; a failed download retried on the next poll's fresh link).
Error replies map HTTP statuses onto the shared kinds (400/422 input, 401/403 auth, 402 credit,
404, 429 with `Retry-After`, 5xx server or busy) with Meshy's message cut short, and withheld if
it echoes the key. A documented refusal of the task request releases the reservation. A failed task reports Meshy's reason. Limits can only be lowered. Meshy is
native only for the same reason as Tripo.

**Not verified live yet:** Meshy's data URI support for models is documented but untested here,
and as with Tripo a returned GLB that needs a mesh decoder extension lands in history but can't
be viewed.

The ignored live test requires `NODECRAFT_LIVE_MESHY=1`, `NODECRAFT_LIVE_MESHY_ACKNOWLEDGE_COST=1`
and `MESHY_API_KEY`, plus separate explicit human spending authorization (about 0.40 USD). It
never runs in CI:

```sh
NODECRAFT_LIVE_MESHY=1 NODECRAFT_LIVE_MESHY_ACKNOWLEDGE_COST=1 MESHY_API_KEY=… \
  cargo test -p nodecraft-providers --features http,meshy --test live_meshy -- --ignored
```

## Higgsfield requests

The optional `higgsfield` adapter (#177) drives the
[Higgsfield platform API](https://docs.higgsfield.ai/docs) at the fixed base
`https://api.higgsfield.ai`. Six catalog models share it:

| Catalog model | Endpoint | Inputs | Settings |
|---|---|---|---|
| `higgsfield.soul-2` | `higgsfield-ai/soul/v2/standard` | a prompt | aspect ratio (seven), 720p or 1080p, 1 or 4 images, prompt enhancement, an optional seed (1–1,000,000) |
| `higgsfield.kling-2.5-turbo-i2v` | `kling-video/v2.5-turbo/pro/image-to-video` | a prompt, an optional negative prompt, one image | 5 or 10 seconds, prompt adherence 0–1 |
| `higgsfield.genjutsu-motion-transfer` | `higgsfield/genjutsu/motion-transfer/v1.0` | an optional prompt, one MP4 source, 1–8 ordered reference images | 480p, 720p or 1080p |
| `higgsfield.genjutsu-object-swap` | `higgsfield/genjutsu/object-swap/v1.0` | an optional prompt, one MP4 source, 1–8 ordered reference images | 480p, 720p or 1080p |
| `higgsfield.genjutsu-restyle` | `higgsfield/genjutsu/restyle/v1.0` | an optional prompt, one MP4 source, 0–5 ordered reference images | a preset, 480p, 720p or 1080p |
| `higgsfield.soul-id-trainer` | `POST /v1/custom-references` (a Train style card) | 1–100 ordered pictures | a name |

Every setting is sent explicitly, defaults included, so a request means the same thing if
Higgsfield's defaults change. Higgsfield's key is two parts; store them in the keychain as one
secret, `<key id>:<key secret>`. A credential that isn't in that shape is refused before anything
is sent, and a provider message that echoes either part is withheld.

**Cost.** Higgsfield bills in credits whose price depends on the account's plan, so the catalog
prices these models as unknown before execution rather than baking in a plan's rate.
`Higgsfield::estimate` asks Higgsfield's estimate endpoint about the exact body a submit would
send (credits and USD, rounded up to the micro). It is the adapter's `Provider::quote`, so a run's
confirmation asks it first (see *Provider quotes* below). An image an estimate uploads is kept,
by content, for the next submit that sends it, so quoting a run doesn't upload twice.

**Genjutsu edits (#179).** Each mode declares its source video edit in the catalog (`edit`: the
operation, the source role, the shortest source, how much of a longer one is used, the smallest
frame and what happens to the sound). All three take sources of at least 4 s and use only the
first 30 s; object swap also needs frames of at least 409,600 pixels. A wired source whose length or
frame size is known (imported or generated MP4, QuickTime, Matroska and WebM files have theirs read from the headers) is
checked before anything is sent. Restyle keeps the source's sound; Higgsfield doesn't document what
motion transfer and object swap do with it, so the picker says so. The price is Higgsfield's list price per started second of the part of the
source that is used: 0.318 USD at 480p, 0.681 USD at 720p and 1.632 USD at 1080p (checked
2026-10-21). An account's credits can make it cheaper, so the quote is the most a run can cost. A
source made earlier in the same run, or whose length couldn't be read, leaves the step unpriced
until it is known.

**Restyle presets.** Restyle needs one of Higgsfield's style presets, which its API lists
(`GET /models/higgsfield/genjutsu/restyle/v1.0/presets`, free). **Refresh option lists** fetches
them as the `higgsfield.restyle_presets` list: each preset's value is its id, which the card
stores and the request sends, and its label is the preset's name. Once fetched, the card's
Preset field is a picker showing the names (#676), and `node.options` lists them too. Entries whose id isn't a UUID, or whose name is blank, over 256 bytes, has
control characters or echoes the key, are left out and counted; a list over 1,024 presets is
refused whole. A restyle without a preset, or with one that isn't a UUID, is refused before
anything is uploaded or paid, and a preset the latest list doesn't have is reported on the card.

**SOUL 2 image to image (#1043).** **Higgsfield SOUL 2 image to image**
(`higgsfield.soul-2-i2i`, `higgsfield-ai/soul/v2/image-to-image`, checked 2026-11-06 against its
[API reference](https://open.higgsfield.ai/models/higgsfield-ai/soul/v2/image-to-image/api-reference))
takes a prompt and exactly one scene image wired to **image** (PNG, JPEG or WebP, under the same
size limit as Kling's image), plus SOUL 2's aspect ratio, resolution, 1 or 4 images, seed and
optional Soul ID with its strength. The scene image is staged through the upload grant, without
the key, and sent as `image_url`; a Soul ID is confirmed ready on the account first, so an
identity that isn't is refused before any upload or payment. No scene image is refused before
anything is sent: an identity never stands in for it. Higgsfield always reworks this model's
prompt from the image, so it has no **Enhance prompt** switch and none is sent. The page states no
price; like SOUL 2 it is priced in credits, so the run is estimated by Higgsfield or needs the
unknown-price consent, and its submit is idempotent like the other queue models.

**Soul IDs (#180).** A Soul ID is an identity trained on the Higgsfield account. SOUL 2's
optional **Soul ID** field (`custom_reference_id`) names one, and **Soul ID strength**
(`custom_reference_strength`, 0 to 1, default 1) is sent only with one. **Refresh option lists**
fetches the account's ready ones as the `higgsfield.soul_ids` list, valued by id and labelled by
name, from `GET /v1/custom-references/list` (free; pages of 50 until an empty one, at most 20). Higgsfield documents the
reference object (`id`, `name`, `model_version`, `status`) but not the list's reply, so a page must
be a list of those objects, bare or under `items`; any other shape, and an account past 1,000, is
refused rather than listed in part. Only `model_version: "v2"` entries whose `status` is
`completed` are listed; ones still training, failed or trained for another SOUL are left out, and
entries that don't read as a reference are counted. Soul IDs belong to the account that trained
them, so before a run is paid the adapter reads the documented `GET /v1/custom-references/{id}`
once, when it stages the body: an id the account doesn't have, one still training (or in a state
Higgsfield doesn't document), one whose training failed (with Higgsfield's reason) or one trained
for another SOUL is refused with that reason, and nothing is billed. A retry of the same job
replays the checked body.

**Training Soul IDs (#680).** A Train style card on **Higgsfield Soul ID training** trains one from its
wired pictures (1–100 PNG, JPEG or WebP, each staged like Kling's image) under the card's name (1–84
characters). It is quoted at Higgsfield's list price, 2.50 USD a request (checked 2026-10-22), and
sends `model_version: "v2"`. Higgsfield documents no idempotency key for creation, so the name sent
carries a tag from the run's idempotency key (`Mara [nc-…]`), and every submit first lists the
account for it: the engine's retry after a lost or unreadable reply adopts the identity already
created instead of training and paying again. A POST this process sent that the list doesn't show
yet fails the job rather than risk a second charge, and says to look for the identity before
training again, since a new run has a new key and trains (and bills) a new one. Only a 400, 401,
403 or 422 that Higgsfield explains counts as refused, letting the same run send it again. The card polls `GET /v1/custom-references/{id}`
until training completes, and keeps a style descriptor naming the identity; a failed training
shows Higgsfield's reason on the card. Training can't be cancelled. When the desktop app records a
training it refreshes the option lists, so the new identity appears in SOUL 2's Soul ID picker,
labelled without the tag, once it is ready.

**Soul IDs are provider-bound handles (#180).** The trained descriptor is a style of family
`soul-2` (`docs/decisions/2026-11-04-soul-ids-as-styles.md`), but unlike a style whose weights are
a file it names an identity only the training account can use. `library.styles` marks it
`portable: false` with the id it names and whether the account whose Soul IDs were last fetched
lists it (`listed`, `unlisted` or `unchecked`; `unreadable` when its descriptor is missing or names no Soul ID). `history.export` and the folder exports refuse to
write it out as a file, and the Share live panel says the project's Soul IDs work only on the
account that trained them. **Use on selected card** (`style.use`) on a SOUL 2 card sets the card's
Soul ID to it, as the picker does, rather than wiring it; family checks keep it off LoRA models.
A project opened on another account keeps every Soul ID setting: with that account's list fetched
the run is blocked as "not one of the available options", and with no list the adapter's free
check refuses it as unknown to this account, still training or failed, before anything is paid.

**Inputs.** Kling's image (PNG, JPEG or WebP whose bytes match their type, at most 20 MiB) is
staged through Higgsfield's upload grant: the adapter asks for an upload link with the key, then
PUTs the bytes to the storage host **without** the key, with only the grant's content type and
storage headers (`x-amz-*`, `x-goog-*`). Both links must be public `https`, and the grant must
name the type asked for. The request names the public link. A Genjutsu source is staged the same way, first and as
`video/mp4` (Higgsfield's uploads take no other video type, so convert a QuickTime or WebM clip
first; planning refuses any other type before anything is sent). Higgsfield takes sources of up to
200 MiB, but NodeCraft reads at most 64 MiB of media for one job, the source and its images
together, so keep the source under that (`run.quote` shows a run over it as blocked). Its
reference images follow in order, at most 20 MiB each. Uploads may take two minutes plus 8 ms
per KiB, enough for a 1 Mbit/s uplink.

**Idempotency and replay.** Each submit carries the run's idempotency key (hashed if Higgsfield
wouldn't accept it as is). The staged body is kept per key and job, so a retry after a lost reply
sends the same bytes under the same key without uploading again, and Higgsfield returns the
original request instead of starting a second one; the engine therefore retries an ambiguous submit.
A different job under the same key is staged afresh. Before the first POST the body is also saved
in the run journal (#664), so a submit cut off by a crash or quit is sent again after the next
launch's resume: the same bytes under the same key, without uploading again, so Higgsfield bills it
once. If the request can't be saved, it isn't sent. If Higgsfield refuses the saved request (its
upload links may have expired), that is reported as possibly billed and nothing is uploaded or sent
anew. A request staged by an older NodeCraft, or one that only lived in memory, still can't be
replayed: after a restart a replay would restage the image, its link would change, and Higgsfield
would answer that the key was used with different parameters. That reply is reported as "may have
been billed" and never retried, so a second charge can't happen silently.

**Replay after a restart, for any adapter.** An adapter that sends a body it built from uploads calls
`SubmitContext::stage` with that exact body (at most 1 MiB) before `paid()`; the engine saves it
with the job in the run journal and refuses the send if that save fails. After a restart the job
has no handle but a staged request, and `Provider::replay` sends it unchanged. Adapters that don't
stage keep the old rule: a job with no handle after a restart is settled as unresolved, never sent
again.

**Errors.** Replies that prove nothing was accepted (400 including "too many concurrent requests",
which waits 15 s, 401 key, 403 credits, 404, 422 validation, 423 blocked, 503 disabled), each with
Higgsfield's reason, release the reservation; anything else, including 5xx and unreadable bodies,
keeps it as possibly billed.

**Status and results.** Polling is every five seconds while queued and three while running. The
status reply must name the request it was asked about. Status and cancel links in replies are
ignored: the key only goes to links the adapter builds from the checked request id. Completed SOUL requests return one to four images and the video models one
MP4; each is downloaded without the key from a public `https` host, checked against the expected
media type and capped (256 MiB each, 512 MiB together), and saved into the project. Higgsfield keeps
results for at least seven days, so a failed download is retried on the next poll. Failed,
moderated (`nsfw`) and cancelled requests report as such.

**Cancel** works only while a request is queued; once it has started, Higgsfield's 400 with its
reason is reported as "runs on and is billed". Any other 400 is an ordinary error.

Higgsfield is native only, like the other storage-backed adapters. Training a Soul ID is #680.

**Not verified live yet:** the request shapes come from Higgsfield's public docs; whether the
account can use each model, and the exact upload header set, are untested here.

The ignored live test requires `NODECRAFT_LIVE_HIGGSFIELD=1`,
`NODECRAFT_LIVE_HIGGSFIELD_ACKNOWLEDGE_COST=1` and `HIGGSFIELD_API_KEY` (`id:secret`), plus separate
explicit human spending authorization (one SOUL image). It never runs in CI:

```sh
NODECRAFT_LIVE_HIGGSFIELD=1 NODECRAFT_LIVE_HIGGSFIELD_ACKNOWLEDGE_COST=1 HIGGSFIELD_API_KEY=… \
  cargo test -p nodecraft-providers --features http,higgsfield --test live_higgsfield -- --ignored
```

## ElevenLabs speech, sound and music

The adapter tracker [#20](https://github.com/CypherNaught-0x/nodecraft/issues/20) is implemented
across the following merged changes. Generation works in the desktop app and headless CLI.
The desktop app and browser preview request the account voice list and streamed previews; the
CLI requests streamed previews (#1070) but not the voice list. The host limits below apply.

| Tracker requirement | Implementation and offline coverage |
|---|---|
| Speech, effects, music and voice changing | [#667](https://github.com/CypherNaught-0x/nodecraft/pull/667); [adapter contract tests](../crates/providers/src/elevenlabs/tests.rs) and [catalog](../assets/catalog/elevenlabs.toml) |
| Voices from the account | [#857](https://github.com/CypherNaught-0x/nodecraft/pull/857); [option-list integration tests](../crates/engine/tests/option_fetch529.rs) |
| Streaming speech previews | [#876](https://github.com/CypherNaught-0x/nodecraft/pull/876) and [#884](https://github.com/CypherNaught-0x/nodecraft/pull/884); [stream contracts](../crates/providers/src/elevenlabs/stream_tests.rs), [engine delivery tests](../crates/engine/tests/audio_previews875.rs) and [card playback tests](../crates/ui-egui/src/app/audio875_tests.rs) |

The [opt-in live tests](../crates/providers/tests/live_elevenlabs.rs) cover a short speech request
and streamed speech. Their existence is not evidence of a live run; paid validation requires
the explicit authorization described below. The tests linked above use fixture or mock data.

The optional `elevenlabs` adapter calls the [ElevenLabs API](https://elevenlabs.io/docs/api-reference)
at the fixed origin `https://api.elevenlabs.io` with the key in the `xi-api-key` header. Every
request is synchronous: the reply body is the audio, always asked for as MP3 at 44.1 kHz and
128 kbps (`output_format=mp3_44100_128`), and must sniff as MP3 or it is refused as malformed.
Six catalog models share it, one per model or endpoint:

| Catalog model | Endpoint | Input | Estimate |
|---|---|---|---|
| `elevenlabs.v3` | `POST /v1/text-to-speech/{voice}` | text, at most 5,000 characters | 0.08 USD per 1,000 characters |
| `elevenlabs.multilingual-v2` | same | text, at most 10,000 characters | 0.08 USD per 1,000 characters |
| `elevenlabs.flash-v2-5` | same | text, at most 40,000 characters | 0.04 USD per 1,000 characters |
| `elevenlabs.sound-effects` | `POST /v1/sound-generation` | a description, 0.5–30 s, optional loop | 0.002 USD per second (0.12 USD per minute) |
| `elevenlabs.music` | `POST /v1/music` | a description, 3–600 s, optional instrumental-only | 0.0025 USD per second |
| `elevenlabs.voice-changer` | `POST /v1/speech-to-speech/{voice}` (multipart) | one recording | by usage (0.12 USD per minute of input) |

Prices are from the [API pricing page](https://elevenlabs.io/pricing/api), checked 2026-10-21.
Speech is priced per 1,000 characters. Admission counts the known prompt's Unicode characters
after trimming it, just as the adapter does; a prompt made earlier in the same run stays
unpriced until it is known. A fanned step reserves the most expensive prompt for each job.
The result records the characters sent as its billable units. Sound effects are 0.12 USD per minute of sound, so the
quote follows the chosen duration. Eleven v3 takes only three stabilities, 0 (creative), 0.5
(natural) and 1 (robust); its slider steps between them and any other value is refused before
sending. Descriptions for sound effects and music are capped locally at 5,000
characters.

Speech and the voice changer take a voice: one of ten premade voices, or a voice id typed in to
override it (ASCII letters and digits, at most 64, so it can't change the request path). The
sliders map onto `voice_settings` (stability, similarity, style and speed 0.7–1.2; the voice
changer sends stability and similarity only). Eleven v3 and Flash v2.5 take an optional ISO 639-1
language code; Multilingual v2 detects the language and is never sent one. The voice changer
uploads MP3, WAV, OGG, FLAC, M4A or AAC, judged by its bytes, at most 50 MiB; it may remove
background noise first.

**The account's voices (#670).** **Your voice** (`voice_id`) names the `elevenlabs.voices` option
list, so **Refresh option lists** fetches the voices the account can use: its own clones and
designed voices, ones added from the library, and the premade ones. The list is free: it pages
through `GET /v2/voices` (100 a page, following `next_page_token`, at most 50 pages) with only the
key sent, and each page is capped at 8 MiB. Voices are valued by id and labelled by name; an
entry whose id isn't letters and digits, or that has no name, is skipped and counted, and a name
or id that echoes the key is never listed. Once fetched, the field is a picker, and a typed id
not in the list is refused before a run; before a fetch it stays a text box.

There is no idempotency key and nothing to poll or cancel, so a submit is never retried
automatically: once the paid request is sent a lost reply may have been billed. The exceptions
are ElevenLabs's documented refusals, which release the reservation: 401 with `detail.status`
`invalid_api_key` or `quota_exceeded`; a 422 validation list (`detail: [{loc, msg, type}]`); and
400 or 429 with `quota_exceeded`, `voice_not_found`, `too_many_concurrent_requests`,
`system_busy` or `max_character_limit_exceeded`. Error replies map onto the shared kinds (auth,
quota as budget, rate limit and busy with `Retry-After`, input errors, server); their messages
are cut short and withheld when they echo the key. Replies over 32 MiB are refused (ten minutes of
music is about 10 MB). Limits can only be lowered.

**Streamed speech previews (#671).** When the runner asks for previews
(`RunLimits::stream_previews`), speech is sent to `POST /v1/text-to-speech/{voice}/stream`
instead, with the same body, and the MP3 is reported as it arrives as
`JobProgress::Running { partial }`: first once 64 KiB (about four seconds) has come, then each
time the audio received doubles, at most ten times, so the previews together copy at most twice
the reply. A preview is reported only once the audio sniffs as MP3. The reply is gathered whole,
capped at the same 32 MiB and read exactly as the one sent at once, so the result is unchanged. It
goes through the same no-redirect transport; a stream cut short is a lost reply, possibly billed,
and keeps the previews already reported. Sound effects, music and the voice changer never stream.
The audio before each chunk is previewed only once that chunk arrives, so the last chunk never
makes a preview: a transport that can't stream hands the whole reply over as one chunk and makes
none, rather than one equal to the result. The desktop app's and the browser's runners ask for previews and their
speech cards play them while the sound arrives (#875, #1070). In the browser the body is read as
`fetch` streams it (reqwest's `bytes_stream`), under the same cap, so previews arrive there too.
`nodecraft-cli run` asks for them as well and writes `<node>: <n> KiB of sound so far` to stderr
as a sound grows, at most once a second per job; stdout keeps the JSON report.

The ignored live tests speak one short sentence with Flash v2.5 (about 0.002 USD) and stream one
through `/stream` with Eleven v3 as `mp3_44100_128`, checking that its previews grow and are never
the whole reply. They require
`NODECRAFT_LIVE_ELEVENLABS=1` and `ELEVENLABS_API_KEY`, plus explicit human spending
authorization, and never runs in CI:

```sh
NODECRAFT_LIVE_ELEVENLABS=1 ELEVENLABS_API_KEY=… \
  cargo test -p nodecraft-providers --features http,elevenlabs --test live_elevenlabs -- --ignored
```

## Editing ComfyUI workflow cards

The card menu's **Edit workflow fields…** (#947) opens media inputs, parameters and results.
Show or hide fields, edit their names and use Up/Down to reorder them, then Apply fields.
Cancel leaves the card untouched. Filter fields searches their names and workflow targets.
Read server nodes, then Reload fields, when the editor has no catalog for the card's server.
The saved mapping travels with the project and Techniques. Applying it is one Undo step;
current values survive hiding, and renamed ports keep their wires. The editor asks explicitly
before disconnecting wires or clearing history after a change of result media types. Finish or
cancel a card's run before editing its fields.

**Dynamic inputs.** Newer ComfyUI nodes have inputs that depend on other inputs: a resize node
shows `width` or `multiplier` by its mode, and a batch node grows one more image each time one is
connected. NodeCraft reads these from the server's node list and treats each as an input of its
own, named as ComfyUI names it in the API format: `resize_type.width`, `images.image0`,
`loras.0.strength`. They can be exposed, checked and sent like any other, in both file formats. A
card using one, or a seed mode, writes workflow config version 3, which older NodeCraft builds
refuse as unsupported.

**Subgraphs and group nodes.** An editor file with subgraphs, or with the older group nodes, is
opened up when it is imported: each one is replaced by the nodes inside it, as ComfyUI does before
it queues a workflow, at any depth. The inner nodes are named by the path to them, so node `4`
inside `8` inside `9` is `9:8:4`, the id ComfyUI's own API export gives it. Values set on the
outside of a subgraph win over the ones saved inside, and a bypassed one passes its input through.
A file that names a subgraph or group node but doesn't hold its contents is refused; open it in
ComfyUI, save it again and import that. Subgraphs nested more than 32 deep, or that contain
themselves, are refused too.

**Seeds.** An exposed seed has a mode beside it, starting as the workflow saved it: **Fixed**,
**Randomise** (each run draws its own), **Add 1** or **Subtract 1** (count from the seed on the
card, going on from the last one it sent, whichever result is showing). The seed on the card stays
the number you set. The result's settings record the seed that was sent, with the mode Fixed, so
using them again makes the same result.

- Numbers stay within what the server says the input takes, and start over at the other end.
- A whole number ComfyUI offers the same modes for, such as the **Int** node's, has a mode too, so
  a seed wired from it changes as it did in ComfyUI. Randomise never draws a negative number.
- After a restart, counting goes on from the card's saved results. A Technique keeps only its own
  result, so inside one Add 1 and Subtract 1 begin again at the seed on the card when NodeCraft is
  restarted, and in every `nodecraft-cli` run. Use Randomise there to never repeat a seed.

New imports expose image/video/audio upload inputs, prompts (including single-line prompt
widgets), seeds, steps, CFG, dimensions and numbers ComfyUI changed after each run. Other scalar widgets, such as reference data,
model choices and custom settings, can be exposed in the editor. Internally linked inputs stay
inside the workflow. Compatible core `PreviewImage` nodes become `SaveImage` nodes in the
imported copy so PBR previews are retained as results; the source workflow file is untouched.
This conversion requires the server to describe both core nodes with the expected image
connection and filename widget. Custom or incompatible previews are left unchanged.

Results remain one list port per media type. Selected saver order is saved in the job handle,
so a resumed local ComfyUI job keeps the same image order. Comfy Cloud also honors that order
when its response supplies node ids; results without node ids retain the server's order after
identified results. Older saved handles retain their previous ordering. Renaming a media list
port writes workflow config version 2, which older NodeCraft builds refuse as unsupported.
For programmatic editing and explicit disconnection/history flags, see [MCP](mcp.md).

## ComfyUI preview pictures

While a sampler works, the desktop app shows the newest picture of what it is making under the
card, below its progress. The card keeps its size and its last result; the picture is never saved,
recorded or used as a result, and goes when the job ends.

NodeCraft asks the server to make previews for its own prompts, with the method set to automatic
(`extra_data.preview_method`), so they appear without starting ComfyUI with `--preview-method`.
Only nodes that send previews have any: a workflow without a sampler shows none. Pictures are read
from the progress socket, at most one a second is shown, and one over 4 MiB, over 4096 pixels a
side, or that isn't a JPEG, PNG or WebP is dropped. Servers that don't say which prompt a picture
belongs to have it shown only while exactly one of NodeCraft's prompts is running there. The
command line and the browser don't ask for pictures, and a run resumed after a restart has none.

## ComfyUI progress over HTTPS

A server at an `https://` address reports progress over a secure WebSocket (`wss://`), as one at
`http://` does over a plain one. The certificate must be one this computer trusts, for that host,
as for every other request; a private certificate authority works once it is in the system's
certificate store. The server's token is sent only after that check. A proxy that doesn't pass
WebSocket upgrades on leaves runs to polling, which reports the queue and the result but no
fraction, node name or picture.

## ComfyUI partner nodes

Partner nodes are ComfyUI's paid nodes: they run on a model maker's service and spend the credits
of a Comfy account. ComfyUI's own window signs in for them; a workflow sent by another program
needs the account's API key. To run them on a server of yours from the desktop app or
`nodecraft-cli`:

1. Save the key as **comfy-cloud** in API keys (the same one Comfy Cloud uses).
2. In the **ComfyUI servers** panel turn on **Send my Comfy key for partner nodes** for that
   server, or set `send_comfy_key = true` in its `[[providers.comfyui]]` entry.

- **Who can read it.** Whoever runs the server can read the key, and some older ComfyUI versions
  also list it in their queue and history for everyone who can open the server. Turn it on only
  for servers you trust. It is off for every server until you do, and changing the address in the
  panel turns it off again.
- **Where it goes.** Only in the `extra_data.api_key_comfy_org` of a prompt whose workflow holds a
  partner node (`api_node` in the server's node list). It is never sent over plain HTTP outside
  this machine or a private IP address, even where the server's own token may be, and never
  follows a redirect. If the server repeats it in an error, it is taken out. The browser app never
  sends it.
- **Not in your pictures.** ComfyUI writes the workflow, and anything under
  `extra_data.extra_pnginfo`, into the images it saves. The key is in neither, so it isn't written
  there (checked with ComfyUI 0.49.3).
- **What it costs.** NodeCraft can't tell the price, so the run shows its cost as unknown and
  needs your agreement; a finite budget refuses it. If the server reports a partner node that the
  quote didn't know about, the run stops before anything is uploaded or queued: check the server
  in the panel, or import the workflow again, and the next quote says so.
- **Never paid twice by itself.** A partner run that fails is not tried again automatically, even
  where another would be (out of memory, say). When the server's answer to the prompt is lost,
  NodeCraft asks the server whether it has the prompt and follows it if so; if not, the run fails
  and says that credits may have been spent. While the server can't be reached, NodeCraft keeps
  asking for the prompt, as it does for one it knows was queued, and never sends it again. Only
  ComfyUI's own queue and history say where the prompt is, or that the server doesn't have it.
  Anything else at its address counts as not being reached, whatever its status: a tunnel's "not
  found" or "bad gateway" page, a sign-in page, JSON that is no queue. (An access token the server
  refuses, HTTP 401 or 403, ends the run at once so you can correct it; the prompt is kept, for up
  to five such answers.) A result file that isn't found, or comes back as a page, is tried a few
  times, and the card's next run fetches it. After about three hours without an answer (three tries
  of an hour each) the run fails, but the prompt is kept: the card's next run, or the next launch,
  asks for it.
- **Stopping it too late** keeps the result: a prompt that has finished by the time the server is
  asked, at the next launch for one, is fetched and not recorded as stopped. ComfyUI stops only
  between two steps, so one whose last step is already running finishes too, and is fetched as well.
- **When you run the card again** after such a loss, NodeCraft looks for the old prompt first and
  sends a new one only if the server doesn't have it. A server forgets its prompts when it is
  restarted, so the card says that this may cost a second time. A run that was stopped before
  anything was sent, or that ComfyUI's own check of the workflow refused, keeps no charge.
  Removing the key, or turning the setting off, before the card runs again changes none of this for
  a prompt that may already have been paid for.
- **Without the key**, such a workflow is sent as before, and the server refuses its partner nodes
  unless it has a key of its own. The error then says what to turn on. As the server may pay with
  such a key, everything above about not paying twice holds for this run too.

## Comfy Cloud workflows

The optional `comfy-cloud` adapter (#16, #865) runs ComfyUI workflows on Comfy's hosted GPUs through
its versioned v2 API at the fixed base `https://cloud.comfy.org`. In **API keys**, save your Comfy
API key under **comfy-cloud**. Open **ComfyUI**, choose **Add Comfy Cloud**, then **Make default**
to import workflows against its node list. Existing Workflow cards can choose the named profile
in their **ComfyUI server** menu. The same Workflow catalog entry, mapping, parameters, media
ports and selected outputs work with either backend; no separate hosted model needs to be added.

The profile is saved in settings with `backend = "cloud"`; the key stays in the OS keychain.
Its address is fixed and cannot be edited. Older profiles without `backend` remain local.
Serverless deployment URLs are not supported by this profile. Checking it reads the node list
without submitting a job; local GPU statistics and queue health are not available for this API.

At the adapter boundary, both the Workflow card's `comfy.workflow`, `comfy.values` and
`comfy.outputs` text inputs and the direct API shape (`params.workflow`, `params.values`) are
supported. Media roles name upload inputs such as `1.image`. Built-in ComfyUI presets use the
same template expansion as local servers and still require their models to exist on the host.

- **Checked first:** the workflow and its overrides are checked against the cloud's
  `/api/object_info` (cached for five minutes) before anything is uploaded, so a missing node or a
  value the cloud doesn't offer costs nothing.
- **Inputs** are sniffed (HDR inputs are refused as for local ComfyUI), conservatively capped at 50 MiB each,
  uploaded to `POST /api/v2/assets` under content-hash names, and referenced from the workflow as
  `core/ASSET` values. Uploads are free and deduplicated, so a failed upload proves no job exists.
- **Submitting once:** `POST /api/v2/jobs` carries an `Idempotency-Key` derived from the run's own
  key. Comfy takes the first request with a key and refuses any later one
  (`idempotency_key_reuse`) without running it, so the same run is never charged twice. Comfy
  Cloud can't look a job up by key, so a submit whose reply was lost is reported as possibly
  billed and never retried automatically (`retry_ambiguous_submit` is false); a re-run gets a new
  key. Comfy's documented refusals that create no job and release the key (429 `queue_full` or
  `rate_limited`, 402 `insufficient_credits`, 422 `invalid_workflow`) are proof that nothing was
  accepted: the reservation is released, and a full queue or rate limit is retried with back-off
  (#631). A 5xx, an unreadable body or a code at another status stays possibly billed.
- **Progress and results:** polling `GET /api/v2/jobs/{id}` reports queue position, the progress
  fraction and message, and failures with the node that failed. Finished outputs are downloaded
  from `/api/v2/assets/{id}/content` with the key, and its redirect to a signed `https` storage
  URL is followed without it (no request follows redirects on its own). Outputs are capped per
  file and in total (256 MiB, all NodeCraft keeps of one run) and in count (256), sniffed, and latents are skipped; an
  expired signed link is a retryable failure so the next poll fetches fresh ones, while Comfy's own
  refusal of a download (a revoked key, an expired asset, blocked content) is reported as such.
- **Cancel** posts to `/api/v2/jobs/{id}/cancel`, which also answers for a job that has finished. The
  job is read afterwards, and a result that is there is kept.
- **Not sent:** the key in `extra_data`. Partner (API) nodes bill extra credits that no NodeCraft
  quote covers, so a workflow using one (`api_node` in the cloud's node list) is refused before
  anything is uploaded or run.

Comfy Cloud bills GPU time, which isn't known before a run. The physical provider binding marks
this work **unpriced**, even when the reused catalog entry is free for a local server and no
node-list check has completed. A finite budget refuses the run before any request. With no
finite budget, the normal cost confirmation requires explicit acceptance of the unknown-priced
jobs; it never presents hosted work as free. Changing profiles invalidates earlier quotes and
prepared runs. Comfy's bill is not yet imported as a settled GPU usage charge in NodeCraft.

The [official v2 API schema](https://github.com/Comfy-Org/docs/blob/main/openapi-v2.yaml) and
[SDK contract](https://github.com/Comfy-Org/docs/blob/main/development/api-development/sdks.mdx)
were checked on 2026-10-24. Upload tags are a JSON array; returned files are ordered by their
workflow node id to preserve the Workflow card's output mapping.

The live smoke test only reads the node list, so it spends no credits:

```sh
NODECRAFT_LIVE_COMFYUI_CLOUD=1 COMFY_CLOUD_API_KEY=… \
  cargo test -p nodecraft-providers --features http,comfy-cloud --test live_comfy_cloud -- --ignored
```

The older `NODECRAFT_LIVE_COMFY_CLOUD` opt-in remains accepted. Neither test runs in CI.

## Luma through fal (#26)

Use the existing `fal` API key account. The Luma catalog entries reuse fal's shipping adapter,
queue, cancellation and resumable handles; they do not need a separate Luma key. The aliases
are live rather than pinned model versions:

| Model | Admitted input | Standard output and quote |
|---|---|---|
| Luma Ray 3.2 | One prompt | 5 or 10-second MP4; 540p, 720p or 1080p at 0.10, 0.20 or 0.40 USD/second |
| Luma Ray 3.2 frames | Prompt, first frame, optional last frame | 5-second MP4 at the same resolution rates |
| Luma Photon | One prompt | One image; 0.019 USD/megapixel, but dimensions are service-selected, so the upfront quote is unknown |

Prices and request contracts were checked 2026-10-24 against the official
[Ray text](https://fal.ai/models/luma/agent/ray/v3.2/text-to-video),
[Ray frames API](https://fal.ai/models/luma/agent/ray/v3.2/image-to-video/api), and
[Photon](https://fal.ai/models/fal-ai/luma-photon) pages. Ray duration is sent explicitly.
Loops require five seconds and no last frame. Ten-second frame animation requires the service's
multi-keyframe API, which is not offered here. HDR, EXR, references and editing are also outside
these modes. Safety screening keeps the service default.

Ray prompts are 1–6,000 characters and Photon prompts 3–5,000, after surrounding whitespace is
trimmed. The shared aggregate text-metadata limit is still 16 KiB. Frames must be PNG/JPEG/WebP,
at most 1 MiB and 1024 pixels per side; they are decoded before payment. Results keep fal's
16 MiB per-file cap for Photon. Ray text/frame clips instead have a 256 MiB per-file and
aggregate cap, also when resumed from a saved handle. Application limits may lower either cap.
Photon images are decoded under the 4096-pixel/16,777,216-total-pixel bounds,
and may be PNG, JPEG or WebP. The generic Photon file schema need not report dimensions; actual
bytes determine them. Ray uses the existing bounded MP4 container check, not a full video decode.

Submissions use the full model path, while Ray's authenticated queue routes use `luma/agent`
and Photon uses `fal-ai/luma-photon`, following the
[queue contract](https://fal.ai/docs/inference-api/queue/submit-path).
Downloads use the existing credential-free HTTPS `fal.media` allowlist and refuse redirects.
An ambiguous paid submission is never replayed. Cancellation is best effort and does not prove
a refund. Returned billable units remain evidence, not an invented monetary invoice. The builtin
browser transport cannot provide no-redirect requests, so these modes require an audited native
transport even though the library builds for wasm.

No paid live calls were made for this change. Ignored `live_luma` tests require both
`NODECRAFT_LIVE_LUMA=1` and `NODECRAFT_LIVE_LUMA_ACKNOWLEDGE_COST=1`, an explicit `FAL_KEY`, and
spending authorization. The Ray smoke requests a 0.50 USD clip; Photon has no exact upfront
total. They never run in CI.

## Deepgram file transcription (`deepgram` feature)

Only a bounded typed error envelope with a recognized matching status/code proves a refusal
before transcription: auth (401/403), credits (402), invalid input (400/422) or rate limit (429).
These release the reservation; a recognized rate limit can retry through the existing scheduler.
Status alone, unknown codes, malformed/oversized bodies, transport loss and server errors keep
possibly-billed evidence and never authorize an ambiguous retry. A proven refusal shows Deepgram's
own reason, made safe to show; no other reply is quoted, since it could hold transcript text.
See the [documented error contracts](https://developers.deepgram.com/docs/errors).


The Deepgram Nova-3 transcription card sends one audio file directly to
`https://api.deepgram.com/v1/listen`. Save an API key under the `deepgram` account in
API keys. The fixed-origin request uses secret `Authorization: Token` credentials and
never follows redirects. This provider has native host setup; the browser has no builtin
transport/key setup for it.

The current card transcribes English with smart formatting. It accepts one WAV, MP3,
FLAC or Ogg input, up to 25 MiB, with readable headers reporting 1–2 channels,
8–192 kHz and a positive duration of at most 30 minutes. These are local limits,
not Deepgram service limits. Header inspection is bounded; Deepgram validates the
encoded audio. Stereo is mixed into one transcript. No prompt, URL input, callbacks,
diarization, live streaming or optional analysis features are sent. Empty text is a
valid result for silence. Responses are capped at 4 MiB and transcripts at 1 MiB.

Every request uses `mip_opt_out=true` to exclude the recording from Deepgram's Model
Improvement Program. Account rates and opt-out can affect pricing. The catalog is
explicitly usage priced: a run needs unknown-price acceptance and neither duration
metadata nor a missing monetary receipt is converted into an invented dollar charge.
The adapter makes one synchronous request with a ten-minute transport timeout. A lost
reply may have been billed, is not automatically retried and has no resumable handle.
Local cancellation cannot confirm remote cancellation or a refund.

Offline fixtures exercise request bounds, transcript parsing, error mapping, actual
host recording, unknown-price admission, no replay after a lost reply and picker selection.
The ignored live smoke requires explicit spending authorization, `NODECRAFT_LIVE_DEEPGRAM=1`
and `DEEPGRAM_API_KEY`; it sends the repository's public tone fixture, never a private file.
No paid live call was made while implementing this adapter.

Sources checked 2026-10-24: [file transcription](https://developers.deepgram.com/docs/pre-recorded-audio),
[request schema](https://developers.deepgram.com/reference/speech-to-text/listen-pre-recorded),
[audio formats](https://developers.deepgram.com/docs/supported-audio-formats),
[model-improvement opt-out](https://developers.deepgram.com/docs/the-deepgram-model-improvement-partnership-program)
and [pricing](https://deepgram.com/pricing).
## OpenAI speech and file transcription (`openai-audio`)

Add an OpenAI key under **API keys → openai**. The native host binds it to the
`openai-audio` catalog provider. Choose **OpenAI Realtime speech** on a Generate audio
card with a prompt, or connect a recording to a Generate text card and choose **OpenAI file
transcription**. These use the same quote, acceptance, budget and result-history commands as
other generated media. The adapter compiles for wasm, but a custom browser host must supply
transport/routing; the shipping browser does not configure paid credentials here.

**OpenAI Realtime speech** (`openai-audio.realtime-mini`) runs `gpt-realtime-2.1-mini`, the
replacement OpenAI names for its speech models, over the Realtime API: one `wss://` session per
job, one response, 24 kHz mono audio saved as WAV. Voices are alloy, ash, ballad, cedar, coral,
echo, marin, sage, shimmer and verse; speed is 0.25 to 1.5; instructions say how to speak. Input is
limited to 4,096 characters.

- It is a conversational model told to read the text aloud. **OpenAI says the words may not match
  the text exactly**, so listen before publishing. Disclose to listeners that the voice is
  AI-generated.
- Opening the session costs nothing; the job counts as paid from the moment a response is asked
  for. A refusal that made nothing releases the charge; anything lost after that point is kept as
  possibly billed and never sent again by itself.
- Sound that already arrived is kept when the speech ends early: the connection is lost, OpenAI
  reaches its token limit or a rate limit, an hour passes, or the file reaches 256 MiB (about an
  hour and a half). The desktop app holds the partial WAV in the queue panel and says why, where it
  can be put on its card or the canvas or discarded; nothing after the card runs on half a reading.
  `nodecraft-cli` has no queue to hold it in, so it records the audio and reports the step as
  `cut_short`. The charge is the tokens OpenAI reported, or the quoted most when it reported none.
  Speech OpenAI's content filter stops is not kept.
- WAV takes 2.9 MB a minute. A file over 16 MiB needs a project that stores large results on disk,
  so a window without that refuses, before anything is paid, a text over 1,000 bytes and a short one
  slower than 0.6.
- The quote is the most a run can cost: up to 0.094 USD for a text of at most 1,000 bytes, up to
  0.67 USD for a longer one or one made earlier in the same run. The finished run is charged the
  tokens OpenAI reports, at the
  [published prices](https://developers.openai.com/api/docs/models/gpt-realtime-2.1-mini).
- The socket uses the operating system's certificates and connects directly: it does not go
  through an HTTP proxy, and a browser cannot use it.

**OpenAI speech** (`openai-audio.mini-tts`) is `gpt-4o-mini-tts-2025-12-15` at `/v1/audio/speech`,
returning MP3. **OpenAI shuts it down on January 6, 2027.** From that day (UTC) NodeCraft no longer
offers it and refuses a run before anything is sent, naming the replacement. A saved card keeps the
model until you change it: **Model ending soon** (later **Model switched off**) on the card opens
the change for review. Voice, speed and instructions carry over; the voices fable, nova and onyx,
and speeds above 1.5, don't exist on the replacement and go back to its defaults, which the review
says. See the [deprecation notice](https://developers.openai.com/api/docs/deprecations) and the
[Realtime guide](https://developers.openai.com/api/docs/guides/realtime-conversations), checked
2026-12-22.

Transcription uses current `gpt-transcribe` at `/v1/audio/transcriptions`, uploading one MP3,
WAV, FLAC, Ogg or M4A recording up to 25 MB, plus an optional context prompt. It returns plain
text in the card history. This initial integration does not expose WebM/video containers,
translation, diarization or realtime transcription. See the
[file transcription guide](https://developers.openai.com/api/docs/guides/speech-to-text).

The MP3 speech model and transcription show **Usage based (USD)**, requiring acceptance of one
unpriced job; there is no guaranteed price ceiling. The MP3 speech model does not return billable token counts. Transcription
records [the published $0.0045/minute rate](https://developers.openai.com/api/docs/models/gpt-transcribe)
only if its response includes valid duration usage; otherwise the cost remains unknown.
Requests never automatically replay after an uncertain paid submission, do not follow
redirects, and cannot cancel a request already sent. Parsed authentication, validation, quota
and rate-limit refusals release the reservation; documented transient rate-limit refusals can
retry under the configured attempt limit. Unknown or oversized error bodies, server errors and
lost replies remain possibly billed. For those uncertain failures, retry manually only after
checking the provider account for any charge. See OpenAI's
[error codes](https://developers.openai.com/api/docs/guides/error-codes).

Offline fixtures cover request shapes, validation and size bounds, redacted errors, duration
billing and actual canvas runs in both directions. The ignored `live_openai_audio` smoke makes
two paid requests only with separately authorized spending, `OPENAI_API_KEY`, and both
`NODECRAFT_LIVE_OPENAI_AUDIO=1` and `NODECRAFT_LIVE_OPENAI_AUDIO_ACKNOWLEDGE_COST=1`.
No live service availability or quality claim follows from offline tests.

## Black Forest Labs: direct FLUX.2 and Kontext (#33, #1060)

In **API keys**, save your Black Forest Labs key under account `bfl`, then select a BFL model on
an image generation card. This uses BFL directly, with no aggregator account.

| Model | Catalog id | Input | Price ([bfl.ai/pricing](https://bfl.ai/pricing), 2026-11-06) |
|---|---|---|---|
| FLUX.2 klein 4B | `bfl.flux-2-klein-4b` | prompt | 0.014 USD first megapixel, 0.001 each more |
| FLUX.2 klein 9B | `bfl.flux-2-klein-9b` | prompt | 0.015 USD first megapixel, 0.002 each more |
| FLUX.2 pro | `bfl.flux-2-pro` | prompt | 0.03 USD first megapixel, 0.015 each more |
| FLUX.2 max | `bfl.flux-2-max` | prompt | 0.07 USD first megapixel, 0.03 each more |
| FLUX.2 flex | `bfl.flux-2-flex` | prompt | 0.05 USD first megapixel, 0.05 each more |
| FLUX.1 Kontext pro | `bfl.flux-kontext-pro` | prompt and one image | 0.04 USD per image |
| FLUX.1 Kontext max | `bfl.flux-kontext-max` | prompt and one image | 0.08 USD per image |

- **FLUX.2 text-to-image** takes one text prompt (up to 16 KiB), an optional 32-bit seed, and
  width/height from 64 to 1984 pixels in steps of 16, and requests one PNG of exactly that size.
  For pro and max, `disable_pup` is not sent; flex's `prompt_upsampling` (on by default), steps
  (50) and guidance (5.0) stay at BFL's defaults. None of those is exposed yet.
- **Kontext editing** takes one text prompt and one PNG, JPEG or WebP image of at most 10 MiB,
  whose bytes must match its type and whose header must read as a whole image of at most 8192
  pixels a side, sent base64-encoded as the schema's `input_image` ("Base64
  encoded image or URL"), plus an optional seed. The output's size follows the input, so the
  request fixes none, and any PNG of at most 4,000,000 pixels and 2048 on a side is accepted.
  Kontext's experimental extra reference images and its aspect ratio are not exposed.
- **Why FLUX.2 editing isn't offered:** the FLUX.2 schemas describe `input_image` only as
  "Path to the input image", their examples are HTTPS URLs, and nothing documents base64 for them.
  NodeCraft doesn't host the person's images at a public URL, so it would have to guess an
  encoding the API may refuse after charging. Kontext's schema documents base64, so editing goes
  there.
- Webhooks, custom endpoints and BFL's safety-tolerance setting are not exposed.

The [official generation API](https://docs.bfl.ai/quick_start/generating_images) returns a
job and its cluster polling URL. NodeCraft validates and saves those, polls the same task
after restart, then downloads the signed result immediately. Only BFL API cluster hosts
receive the key; image downloads use the documented `delivery.*.bfl.ai` service without
credentials or redirects. Replies are capped at 64 KiB, image bytes at 32 MiB, decoded
image allocation at 64 MiB, and output geometry must match the request. Native desktop
transport is supported; the built-in browser transport returns an unsupported error.

**Price (#1062, checked 2026-11-06).** [BFL pricing](https://bfl.ai/pricing) lists FLUX.2
[klein] 4B at "1st MP $0.014 / Add'l MP $0.001" (and $0.001/MP per reference image, which
text-to-image doesn't send), billed in credits of $0.01
([docs](https://docs.bfl.ai/quick_start/pricing)), with "Resolution … rounded up to the next MP"
of 1024 × 1024 pixels. The card's width and height are known before the run, so the quote follows
BFL's list price as checked (the invoice itself is in credits): 0.014 USD for the default 1024 × 1024, 0.001 USD more per started megapixel above the
first (at most 0.017 USD at 1984 × 1984), through the catalog's `per_output_megapixel` pricing.
A run needs that price accepted, and a budget counts it. A finished image is charged the `cost` in
BFL's receipt ("Cost in credits for this request",
[API reference](https://docs.bfl.ai/api-reference/)) at 0.01 USD a credit, or the estimate when the
receipt names none; the saved handle carries it, so a restart keeps it. Once the paid request is sent, lost replies are never retried
automatically: BFL documents no idempotency key. A documented refusal (bad input, no credits, too
many active tasks) releases the reservation, with BFL's reason. Cancellation stops local waiting but
cannot confirm a remote stop or prevent billing. A successful saved handle can be resumed
without sending another create request.

Offline fixtures exercise request bounds, queued/running/failure states, saved handles,
credential isolation, corrupt/oversized output, ambiguous paid replies and the real RunHost.
An ignored paid smoke test requires both explicit spending authorization and
`NODECRAFT_LIVE_BFL=1` with `BFL_API_KEY` supplied privately. It is never run in CI.
The current endpoint and statuses were verified against the
[official OpenAPI](https://api.bfl.ai/openapi.json) on 2026-10-24.

## Runway video (#25)

Store a Runway developer API key under `runway` in API keys. The desktop, CLI and headless
provider setup route the builtin `runway.gen4-5` and `runway.gen4-turbo` models to the same
adapter. Gen-4.5 accepts a prompt alone or a prompt with one first-frame image; Turbo requires
that image. Prompts are limited to 1,000 UTF-16 units. Inputs are PNG/JPEG/WebP, at most 3 MiB
and 4096 pixels per side. These are NodeCraft's local bounds; larger inputs must be resized.
The catalog offers Gen-4.5's shared landscape/portrait sizes and Turbo's six frame sizes.
Video editing, reference sets, audio generation and premium output formats are not offered.

Duration is sent explicitly (2–10 seconds) and the catalog quotes standard MP4 at 0.12 USD per
second for Gen-4.5 and 0.05 USD per second for Turbo, excluding tax. Sources checked 2026-10-24:
[Runway pricing](https://docs.dev.runwayml.com/guides/pricing/) and
[the API schema](https://docs.dev.runwayml.com/openapi.json). The API's optional terminal
nonnegative credit count is recorded as cost at 0.01 USD/credit when representable. Missing cost,
negative credit adjustments or an overflowing conversion leave usage unknown and retain the
conservative estimate; they do not discard a successful video. Turbo omits the unsupported
`outputFormat` field and uses its standard MP4 default.
Input safety refusals may be billed. No paid live verification was performed for this change.

One paid create returns a resumable UUID. The shared runner polls at five-second intervals.
A lost reply may hide a billed task: Runway has no documented submission deduplication, so an
uncertain create is not retried. A create it documents as refused (400, 401, 429) made no task: it
releases the reservation and names the field Runway rejected. The same reply to a later status check
or cancel says nothing about the task, so its message still warns that it may be billed. A failed
result download resumes the task and obtains a fresh link. JSON replies are limited to 64 KiB;
videos to 256 MiB. The downloaded MP4 must have readable headers, dimensions no greater than 4096
pixels and duration no greater than 60 seconds; this checks the container metadata, not every
encoded frame. Only public CloudFront HTTPS result links are admitted. API credentials never
accompany downloads and redirects are refused.
The builtin browser transport cannot provide no-redirect requests, so it refuses this adapter;
wasm compilation is supported for hosts with an audited transport.

Cancellation reads the task first and refuses to delete an already completed video. Runway's
DELETE can still race completion and remove that result; cancellation does not guarantee a
refund. Already missing/cancelled tasks count as stopped. See
[Runway task management](https://docs.dev.runwayml.com/api/).

`live_runway` is ignored and requires `NODECRAFT_LIVE_RUNWAY=1`,
`NODECRAFT_LIVE_RUNWAY_ACKNOWLEDGE_COST=1`, and `RUNWAYML_API_SECRET`; run it only with spending
authorization. It requests one 2-second Gen-4.5 clip (0.24 USD before tax), never in CI.

## Hugging Face text (`huggingface` feature)

The builtin GPT OSS 120B (Groq) card calls
`https://router.huggingface.co/v1/chat/completions` using the existing OpenAI-compatible
chat client. Its explicit model id `openai/gpt-oss-120b:groq` selects Groq through the HF
router; it does not select whichever provider is fastest or cheapest. The public router
model listing reported this route live on 2026-10-24. Availability can still change.

In the native app, save an HF token with Inference Providers permission in API keys under
`huggingface`. It is sent only as a secret Authorization bearer header. Project files never
contain the token. The browser has no builtin transport/key setup for this catalog provider.

The card accepts text only: at most 64 turns and 1 MiB total text. Requested completion tokens
are limited to 1–8,192, default 2,048; reasoning can consume part of the allowance. The existing
client bounds responses and streaming, retains token usage, and maps payment-required to Budget,
auth failures to Auth and ordinary 429s to RateLimited (quota-coded 429s to Budget).
Pricing is explicitly ByUsage: account credits, changing rates and provider-specific usage mean
this adapter does not claim a dollar quote or actual charge. Normal unknown-price acceptance is
required. No ambiguous paid submit is replayed, no polling handle exists and local cancellation
cannot confirm a remote stop or refund. Images, tools, embeddings and other HF tasks are outside
this text adapter.

Offline fixtures cover routing, request bounds, streaming, errors, real host admission and the
lost-reply driver path. The opt-in smoke test requires `NODECRAFT_LIVE_HUGGINGFACE=1` and
`HF_TOKEN`; ordinary tests do not make paid requests.

Contract references: [router and provider selection](https://huggingface.co/docs/inference-providers/en/index),
[chat request schema](https://huggingface.co/docs/inference-providers/tasks/chat-completion),
[billing](https://huggingface.co/docs/inference-providers/pricing).

## Gemini text (`gemini-llm` feature)

The Gemini 3.8 Flash text card (#44) calls Google directly through its documented
OpenAI-compatible chat endpoint. Add the API key to the existing `gemini` account in
API keys, choose **Gemini 3.8 Flash** on a text generation card, and accept the usage-based
price before running. No gateway or new SDK is needed. The native host is wired; browser
provider settings do not expose this adapter yet.

Text to text: at most 64 input turns and 1 MiB total text, with a requested
`max_tokens` between 1 and 65,536 (default 4,096). The host's usual streaming text path is
supported. Images, PDFs, audio, tools, thought-signature replay, grounding and Interactions
state are outside this card's scope; video goes through the Interactions API (below). Output uses the shared chat response/stream byte caps.

Google returns token usage; this adapter does not infer an exact dollar cost across account
tiers and thinking usage. Quotes therefore remain explicitly unknown, never free. Lost,
malformed or interrupted replies are never automatically resubmitted. A sent synchronous
request cannot confirm remote cancellation and has no resumable polling handle. Credentials
use secret headers and the shared transport's redirect protections.

Offline contract, real host-routing, unknown-price admission, lost-reply driver and actual
picker tests run in CI. The opt-in smoke test makes one real request and may cost money:
`NODECRAFT_LIVE_GEMINI_LLM=1 GEMINI_API_KEY=… cargo test -p nodecraft-providers --features
http,gemini-llm --test live_llm live_gemini44`. It is disabled unless explicitly enabled.

Contract checked 2026-10-24: [compatibility API](https://ai.google.dev/gemini-api/docs/openai),
[model limits](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash),
[pricing](https://ai.google.dev/gemini-api/docs/pricing). This implements #44 by adapter reuse,
not a new native `generateContent` or Interactions dialect; #489 remains a separate discussion.

### Video to text (#84)

Wire one to ten videos into the card's **video** input and it answers about them. The
compatibility endpoint documents text, image and audio parts but no video, so a job that carries
a video is sent as one stateless Interactions request instead (`POST /v1beta/interactions`, the
key in `x-goog-api-key`, `store`, `background` and `stream` false), with the prompt first and
each video inline as base64 (`{"type": "video", "mime_type": …, "data": …}`).
`max_tokens` is sent as `generation_config.max_output_tokens`, thought summaries are off, and
the answer is every `model_output` text part in order. It is not streamed: the answer arrives
whole.

- **Types:** `video/mp4`, `video/mpeg`, `video/mpg`, `video/mov`, `video/avi`, `video/x-flv`,
  `video/webm`, `video/wmv` and `video/3gpp`, the reference's list. NodeCraft names QuickTime
  files `video/quicktime`; they are sent as `video/mov`, Google's name for that container (the
  one mapping that is ours, not Google's). The mode lists these in `reads.video_types`, so
  planning refuses any other type, Matroska included, before the run is quoted.
- **Size:** the whole request, base64 included, must be under 20 MB, so about 14.9 MB of video
  in all. The guide says inline data suits requests under 20 MB and to use the Files API above
  that; its table also says 100 MB, and the lower figure is kept. Larger videos need a Files API
  upload, which is not implemented. The mode declares `reads.video_bytes = 14990000` (what fits
  after base64, with about 13 KB left for the prompt), so `run.quote` and `run.start` refuse
  wired videos whose stored sizes total more, before anything is reserved or sent. The adapter
  checks the exact request again (a long prompt can still push it over) before sending.
- **Frames:** Google samples a video at one frame a second by default and says models with a 1M
  context read up to 3 hours at the default (low) media resolution. The catalog declares
  `frames = { every_ms = 1000, max = 10800 }`, so planning refuses a video whose known length
  is over three hours before quoting it. Clipping, custom frame rates, media resolution and
  agentic processing are not offered. Timestamps and speaker labels are not declared.
- **Cost and failure:** the video is billed as input tokens (about 100 a second at the default
  resolution) on top of the prompt; pricing stays by usage. Once sent, a lost or failed reply
  says it may have been billed and is never replayed. Google documents no token-limit error for
  the Interactions API, so a refusal shows the HTTP status and Google's documented error `code`
  (never its message); it is not recognised as a context-window refusal, and video tokens are
  not counted by planning's own context check. A reply that is not `completed`, has a
  non-text output or an unknown step type is refused whole, with no partial answer kept.

Contract checked 2026-11-03: [video understanding](https://ai.google.dev/gemini-api/docs/video-understanding),
[Interactions reference](https://ai.google.dev/api/interactions-api),
[compatibility API](https://ai.google.dev/gemini-api/docs/openai),
[API errors](https://aistudio.google.com/docs/api-errors). The guide and compatibility pages now
redirect to `aistudio.google.com/docs/…`, the reference to
`aistudio.google.com/api-reference/interactions-api`. Not verified live: no paid request has been sent,
so whether a reply echoes the input video in its steps (the adapter allows a 32 MiB reply in
case it does) is unconfirmed.


## Grok Imagine through fal

Issue #31 uses the existing `fal` provider and its stored fal key. Enable the existing fal
runtime; pick **Grok Imagine Image 2.0**, **Image 2.0 edit**, **Video 1.5**, or **Video 1.5
frame**. A direct xAI key is not a fal credential. The catalog and adapter build for WebAssembly,
but the builtin browser HTTP transport refuses no-redirect requests before fetch. These models
need the native fal runtime or an audited host transport that provides that guarantee.

Contracts and prices checked **2026-10-27** against the official
[image schema](https://fal.ai/models/xai/grok-imagine-image/v2.0/text-to-image/api),
[edit schema](https://fal.ai/models/xai/grok-imagine-image/v2.0/edit/api),
[video schema](https://fal.ai/models/xai/grok-imagine-video/v1.5/text-to-video/api),
[first-frame schema](https://fal.ai/models/xai/grok-imagine-video/v1.5/image-to-video/api),
[image rates](https://fal.ai/grok-imagine-image-2.0), and
[video rates](https://fal.ai/grok-imagine-video-1.5).

- Image 2.0 makes 1–10 outputs, with JPEG, PNG or WebP and the schema's aspect ratios. Choose
  low/medium at 1K/2K: **$0.04/$0.06** per low-quality output and **$0.06/$0.08** per medium
  output. Image editing takes 1–5 `images` and adds **$0.01 per reference image per request**.
  The API schema supersedes older overview counts. The four presets avoid automatic quality
  and 1.5K, whose fal price is not listed in the checked table.
- Video 1.5 makes one 1–15 second MP4 with included native audio: **$0.08/$0.14/$0.25 per
  second** at 480p/720p/1080p. Frame mode requires one `first_frame`, adds **$0.01**, and follows
  its framing; it sends no aspect-ratio setting. Text mode offers seven explicit ratios.
- References are verified PNG/JPEG/WebP, at most 1 MiB and 1024 pixels per axis each. Five
  base64 edit references fit the model's 8 MiB request cap. Image results have a 16 MiB per-file,
  160 MiB aggregate and 4096-pixel per-axis cap; ten results share 167,772,160 pixels. Video
  results use the 256 MiB per-file/aggregate video cap, also when resuming saved tasks. Hosts
  may lower all these bounds.
- Quotes include reference fees from the wired values. A fixed first-frame count is known
  even before the frame finishes. An unknown upstream reference list stays unpriced and needs
  the existing explicit unpriced-job consent; finite budget caps refuse it. Fanout quotes are
  conservative per-item upper bounds.

Safety stays enabled. Native passthrough, synchronous data URLs, video reference/edit/extend
modes and Lite/legacy aliases are outside this integration. Unknown fields and roles refuse
before sending. Saved queue handles poll/cancel only canonical fal routes; output fetches use
fal storage without the API key, and redirects remain refused.

fal's [xAI model warning](https://fal.ai/models/xai/grok-imagine-image) says policy violations
can still be charged. Generation/moderation failures therefore retain possibly billed
reservations. A lost submit reply never triggers a new paid create; accepted handles resume.
Cancellation does not promise a refund. Fixtures and RunHost tests are offline; the opt-in
`grok31_live_smoke` needs `NODECRAFT_LIVE_GROK=1` and `FAL_KEY` and spends $0.04 for one image.

## LTX video through fal

Issue #30 uses the existing **fal** adapter and keychain account. Select **LTX 2.3 Pro (fal)**
for text-to-video or **LTX 2.3 Pro frames (fal)** for a first frame and an optional last frame.
Both require a prompt and offer optional generated sound. These are live Pro aliases,
`fal-ai/ltx-2.3/text-to-video` and `fal-ai/ltx-2.3/image-to-video`, checked on 2026-10-27 against
[fal's text schema](https://fal.ai/models/fal-ai/ltx-2.3/text-to-video/api) and
[frame schema](https://fal.ai/models/fal-ai/ltx-2.3/image-to-video/api).

The supported subset is 6/8/10 seconds, 1080p/1440p/2160p, 16:9 or 9:16 and 24/25/48/50 fps.
The FPS choice is stored as text in the catalog and sent as a JSON integer. Frame inputs are
PNG/JPEG/WebP, at most 1 MiB and 1024 pixels on either axis, fully decoded before submission.
Unknown settings, extra roles, missing first frames, malformed images and requests exceeding
configured geometry limits fail before HTTP. There is no seed, automatic aspect ratio, audio
input, Fast variant or native LTX credential in this integration.

[fal's model page](https://fal.ai/models/fal-ai/ltx-2.3/text-to-video) currently conflicts with
itself: its request price says 0.08 USD/s at 1080p, while its explanatory table says 0.06 USD/s.
NodeCraft therefore shows usage pricing with an **unknown total** and requires explicit
acceptance of one unpriced job. It does not invent an invoice from these rates. Billable-unit
headers remain optional observed evidence, separate from money. The configured time hint is
editorial metadata and is not a measured latency.

Accepted tasks retain fal's canonical `fal-ai/ltx-2.3/requests/<id>` status/result/cancel routes
for saved-handle resume. An ambiguous submission is not replayed; cancellation is best effort.
One MP4 result may be downloaded up to 256 MiB, with the same aggregate limit. Downloads use
fal storage only, carry no API key, reject redirects and validate the actual MP4 container.
The queue, transport and platform support remain those of the existing fal adapter.

Offline contracts cover schemas, all advertised choices, input/refusal bounds, saved-handle
polling/cancellation, output authority and error mapping. Actual RunHost fixtures cover
unknown-price consent, imported first/last frames, verified output bytes and a lost paid reply
with retries enabled. The ignored `ltx30_live_smoke` requires `NODECRAFT_LIVE_LTX=1` and `FAL_KEY`
and may charge for one six-second 1080p clip; it is never run by CI.


## Stability AI direct

The optional `stability` feature adds three first-party models on the existing cards:
**Stable Image Core** (`stability.image-core`), **Stable Audio 3 Large** (`stability.audio3`)
and **Stable Fast 3D** (`stability.fast-3d`). Add a Stability API key under the `stability`
account in API keys. **Test** uses the free authenticated balance endpoint, never a generation.
The adapter is available in the desktop app and CLI; the browser host refuses setup because its
built-in transport cannot guarantee authenticated no-redirect requests. No live API or browser
CORS behavior was tested for this change.

These are distinct from the SD3.5 Large and Audio 3 Small models offered through
[fal](https://fal.ai/models/fal-ai/stable-diffusion-v35-large) and
[fal Audio 3 Small](https://fal.ai/models/fal-ai/stable-audio-3/small/music/text-to-audio).
The aggregator inventory did not establish current official 3D coverage for the chosen model.
Using the direct APIs gives all three chosen families one key and one origin; it does not add
all Stability editors, older models or every available variant.

Rates were checked on 2026-10-27 against the
[current pricing reference](https://docs.stability.ai/pricing),
[Core operation](https://docs.stability.ai/api-reference/generate/stable-image-core),
[Audio 3 operation](https://docs.stability.ai/api-reference/stable-audio/text-to-audio),
[Fast 3D operation](https://docs.stability.ai/api-reference/3d/stable-fast-3d) and
[current OpenAPI](https://docs.stability.ai/openapi.json): one credit is 0.01 USD, with
Core 3 credits, Audio 3 8 credits and Fast 3D 10 credits per successful generation. The
[legacy pricing page](https://platform.stability.ai/pricing) still lists Audio 3 at 26 credits;
the catalog follows the migrated reference, whose pricing, operation and OpenAPI agree on 8.
These dated estimates are separate from an observed invoice and should be checked again when
updating the adapter. No claim is made that the two pricing pages agree.

Core sends one prompt (up to 10,000 characters), optional negative prompt, one of nine aspect
ratios and PNG/JPEG/WebP output, with a seed from 0 to 4,294,967,294 (0 means random).
The API returns a 1.5 MP image. The host admits up to 16 MiB and 4096 pixels per side, probes
and decodes its actual format, and refuses a filtered finish reason. Fast 3D takes one wired
JPEG/PNG/WebP image. Its host limits are 4 MiB and 64–2048 pixels per side, stricter than the
API's total-pixel limit. Texture resolution, foreground ratio, remeshing and an optional positive
vertex limit are exposed. It validates and keeps the original self-contained GLB up to 64 MiB;
embedded texture colors are sampled by the existing viewer, and export retains original bytes.

Audio 3 sends an explicit 1–380-second duration, 4–8 steps, prompt guidance and optional seed,
requesting stereo 44.1 kHz WAV. Its 128 MiB result allowance covers long WAVs without the image
adapter's smaller quota. A versioned handle persists the accepted generation id and duration.
Polling resumes that id on the same authenticated API; pending responses must identify the same
job, and WAV chunks, PCM/IEEE-float sample formats (including standard extensible headers),
frame alignment, byte rate and actual data duration are checked before history is written. Results are
available from Stability for 24 hours, according to its reference.

No redirect or remote-supplied URL is followed. All three modes use normal cost consent and
budgets. Parsed documented validation, auth, credit, moderation and rate-limit refusals release
the reservation; unparsed replies, lost creates and server errors remain possibly billed and
are not automatically submitted again. Transient audio poll failures retry the original id.
Stability documents no cancellation endpoint or create idempotency guarantee, so cancellation
cannot promise that a generation stops or is refunded. An error shows Stability's own list of
problems under the rules in "Submission certainty"; keys and whole error bodies never enter the
project or a message.

Offline contract and RunHost tests cover all three media families, cost consent, exact dated
prices, refusal billing, lost replies and audio resume. The ignored `live_stability_one_chosen_family`
smoke requires explicit spending authorization, `NODECRAFT_LIVE_STABILITY=1` and
`STABILITY_API_KEY`. `NODECRAFT_LIVE_STABILITY_MODEL` selects `stable-image-core` (default,
0.03 USD), `stable-audio-3` (0.08 USD, one second) or `stable-fast-3d` (0.10 USD, a public-safe
fixture image). The adapter itself never reads these environment variables. Live tests are not
run by CI. The API key check is documented in the official
[v1 user reference](https://prod-nlb.stability.ai/docs).

## Alibaba through fal

Issue #32 reuses the **fal** connection and its stored key for Alibaba's current cloud
models. Direct DashScope credentials are not needed. Choose **Qwen-Image 3** on an Image
card or **Wan 3.0** on a Video card. Native HTTP or an audited custom transport is required;
the builtin browser transport refuses the no-redirect operation before fetch. All library
and app code still compiles for WebAssembly.

Contracts and rates were checked on 2026-10-27 against these primary sources:

| Catalog model | API contract | Supported inputs |
|---|---|---|
| `fal.qwen-image3` | [Text to image](https://fal.ai/models/alibaba/qwen-image-3/text-to-image/api) | One prompt, 1–5000 characters |
| `fal.qwen-image3-edit` | [Image editing](https://fal.ai/models/alibaba/qwen-image-3/edit/api) | Prompt and one to three ordered `images`; refer to them as image 1, image 2, image 3 |
| `fal.wan3` | [Text to video](https://fal.ai/models/alibaba/wan-3.0/text-to-video/api) | Prompt, 1–20,000 characters |
| `fal.wan3-i2v` | [Frame animation](https://fal.ai/models/alibaba/wan-3.0/image-to-video/api) | Required `first_frame`, optional `last_frame`, optional prompt up to 20,000 characters |

Qwen returns one to six PNG, JPEG or WebP images. Explicit **1K square (1024×1024)** and
**2K square (2048×2048)** presets cost **$0.04** and **$0.075 per output**, respectively,
for both [generation](https://fal.ai/models/alibaba/qwen-image-3/text-to-image) and
[editing](https://fal.ai/models/alibaba/qwen-image-3/edit). The family overview's flat $0.075
summary omits the model pages' 1K tier. Output count multiplies the chosen tier; no reference
surcharge is published. Automatic dimensions and arbitrary aspect ratios are not offered.
Negative prompts are limited to 500 characters. Prompt expansion is explicit and defaults on.

Qwen edit references must be JPEG, PNG or WebP, at most **1 MiB** each and **384–1024 pixels
on each axis**. PNG must have **no alpha channel**, even if every pixel is opaque. These
limits are checked from the actual image before a paid request. The remote API allows
larger inputs; NodeCraft deliberately keeps its bounded host image path. Three encoded
references fit the edit-only 8 MiB request allowance.

Wan returns one MP4 with an explicit duration of **2–30 seconds**. Published rates for both
[text](https://fal.ai/models/alibaba/wan-3.0/text-to-video) and
[frames](https://fal.ai/models/alibaba/wan-3.0/image-to-video) are **$0.05/s at 480p**,
**$0.10/s at 720p** and **$0.20/s at 1080p**. The default is five seconds at 720p ($0.50).
Both modes expose aspect ratio, audio (on), prompt expansion (on) and thinking (off).
Frame inputs use PNG/JPEG/WebP, at most 1 MiB and 1024 pixels per axis. Smart duration and
the separate reference-to-video mode are not offered.

Both families accept an optional fixed seed from 0 through 2147483647. An unset seed lets
the service choose; this control does not promise a new random seed for each variation.
Safety remains enabled. Unknown parameters, inputs, counts and unsupported formats fail
before HTTP. Quotes are dated estimates; provider billable-unit headers remain evidence
rather than fabricated dollar invoices.

The shared queue saves accepted handles, supports resume and best-effort cancellation,
and never replays ambiguous paid creates. Canonical queue roots are `alibaba/qwen-image-3`
and `alibaba/wan-3.0`. Only fal storage is downloaded, without credentials or redirects;
actual image codecs or the MP4 container are checked. Qwen batches allow six images with
16 MiB per file and 96 MiB total. Wan clips allow 256 MiB per file/total, including resumed
handles. Other fal models keep their existing limits.

Offline fixtures exercise exact request fields, bounds, quotes, consent, typed outputs and
uncertain billing without API credit. Live generation has not been run. The ignored
`alibaba32_live_smoke` requires explicit test opt-ins plus `FAL_KEY` and spends $0.04 on one
1K Qwen image; it never runs in CI.

## Recraft through fal

Choose **Recraft V4.1 raster (fal)** or **Recraft V4.1 SVG (fal)** on an Image card.
Both use the existing **fal** connection and key, queue, saved task handles, cancellation
and cost consent. The standard rates checked on 2026-10-27 are **$0.035 per raster image**
and **$0.08 per SVG**, one image per job. They are dated estimates, not an invoice.

Primary contracts: [raster API](https://fal.ai/models/fal-ai/recraft/v4.1/text-to-image/api)
and [SVG API](https://fal.ai/models/fal-ai/recraft/v4.1/text-to-vector/api); rates:
[raster model](https://fal.ai/models/fal-ai/recraft/v4.1/text-to-image) and
[vector model](https://fal.ai/models/fal-ai/recraft/v4.1/text-to-vector).
The [native Recraft API](https://www.recraft.ai/docs/api-reference/models/recraft-v4-1)
offers additional variants/operations; this integration covers the two standard fal aliases.
Native image-count and seed controls are not fields in these fal contracts and are not sent.

Each job takes a prompt of 1–10,000 characters and one of the six fixed fal size presets.
An optional palette is a comma-separated list of up to six `#RRGGBB` colours; optional
background colour is one `#RRGGBB`. Safety stays enabled. Unknown fields, invalid colours,
oversized prompts and unsupported inputs refuse before paid HTTP. The adapter never
replays a lost or ambiguous paid POST. Downloads are bounded to 16 MiB per image and use
no credential or redirects. Recraft additionally allows the exact documented falserverless
Google Storage bucket; this does not widen other fal model or style-weight delivery hosts.

SVG results retain their original **image/svg+xml** bytes through history, extraction,
project save/reopen and original `.svg` export. SVG files can also be imported onto Image
cards. Native card/history previews render cached rasters off the UI thread. Safe static
content beyond the current preview renderer—text/fonts, stylesheets, filters, patterns or
embedded images—keeps the original and shows an unavailable-preview explanation. This
does not claim complete SVG 2 rendering or font substitution. Browser builds retain and
export SVG but do not rasterize SVG on the frame thread.

SVG originals have separate structural limits: 16 MiB encoded, 65,536 XML nodes, depth 64,
250,000 path/point/dash entries, cycle-checked bounded references, intrinsic axes up to
16,384 and 16,777,216 pixels. Lower provider/host limits also apply. Logical document work,
preview nodes/paths, raster pixel passes and scratch are independently bounded. Scripts,
event handlers, animation, DTD/entities, foreign content, external/network/file/font
resources and unsafe CSS refuse. No system fonts/files are loaded.

For raster-only image tools or provider references, add **Rasterize SVG**, connect the SVG
Image output and choose the longest edge (1–2048 pixels). This deterministic local action
runs through ordinary node/run commands, produces PNG, and leaves the original SVG intact.
Unsupported preview features also refuse rasterization instead of silently disappearing.
Raster consumers do not automatically convert SVGs before a paid request.

Offline authored fixtures cover SVG admission, limits, actual previews, exact-byte export,
round trips and billing uncertainty. No paid generation was used. The ignored
`recraft35_live_smoke` requires `NODECRAFT_LIVE_RECRAFT=1`, explicit cost acknowledgement
and `FAL_KEY`; it spends $0.035 on one raster image and never runs in CI.

## Magnific Precision V2

Add your current Magnific API key under **magnific** in API keys, then connect one Image
source to a Generate image card and choose **Magnific Precision V2**
(`magnific.precision-v2`). The API uses `https://api.magnific.com` and
`x-magnific-api-key`; a fal key is a different account. The key's **Test** action reports
that no free verification request is known and sends nothing. It never buys an upscale to
test a key. This integration needs the desktop or native CLI host and streamed project
storage; browser and Classic in-memory projects refuse before submission.

The supported client subset is one upright, static PNG, JPEG or WebP, at most **1 MiB** and
**1024 pixels per axis**. Choose **2×** or **4×**, with **Sharpen**, **Smart grain** and
**Ultra detail** integer controls from 0 to 100 (defaults 7, 7 and 30). Flavor stays `photo`
and NSFW filtering stays enabled. Apply EXIF rotation/reflection locally before submitting.
Text retained on the card does not guide this model. No prompt, seed, image-count,
output-format, webhook or deduplication field is invented. Other Magnific models and larger
scales are outside this initial integration.

The current [Precision V2 API](https://docs.magnific.com/api-reference/image-upscaler-precision-v2/post-image-upscaler-precision-v2)
and [overview](https://docs.magnific.com/api-reference/image-upscaler-precision-v2/overview)
were checked on **2026-10-27**. [API pricing](https://docs.magnific.com/pricing) consumes
organizational credits even when a plan includes unlimited use in the web app. No verified
current credit-to-currency rate is available, so the quote is **unknown**, never free or a
fixed EUR amount. Re-checked 2026-11-06 (#1062): the [pricing page](https://docs.magnific.com/pricing)
says only that calls deduct credits, and the
[Precision V2 overview](https://docs.magnific.com/api-reference/image-upscaler-precision-v2/overview)
that pricing "is based on output image area in pixels … See the Pricing page for current
rates", which states none; the detailed credit page it links refused to load. Third-party
figures disagree and aren't a source. Running requires explicit acceptance of one unpriced job; finite monetary
budgets cannot establish that an unknown price fits. The adapter does not invent an invoice.

Submission stores a task UUID for polling after restart. A documented 400 or 401 releases the
reservation, with Magnific's reason. Lost or ambiguous paid replies are
never automatically replayed, and the API has no documented remote cancellation contract.
Cancelling locally does not promise to stop the provider or avoid credit consumption. The
[quickstart](https://docs.magnific.com/quickstart) says output links expire **30 minutes after
generation** and cannot be recovered. NodeCraft downloads a completed result promptly;
resuming a task after that interval cannot guarantee recovering its file and never silently
pays for a replacement.

One actual PNG, JPEG or WebP result must match the input dimensions times the selected
factor, within 4096 pixels per axis and 16,777,216 pixels. Per-result and aggregate byte
limits are 256 MiB. Before payment, expected geometry must also fit a separate 256 MiB
decoder raster budget: 16 bytes per output pixel covers RGBA16 and a possible full EXIF
orientation copy. Lowered host budgets apply to this check too. This bounds those raster
owners, not codec-private workspace or process RSS. These are NodeCraft limits, not a claimed
vendor ceiling. Downloads use the exact documented `ai-statics.freepik.com` delivery host,
carry no API key and follow no redirects. Original bytes are retained in history and saved
projects. Large originals are hashed and sealed by the shared result worker, then adopted
without copying them on the UI thread. A local storage failure retains the paid original for
retry. Storage admission follows executed catalog endpoints, including custom model ids and
deferred Technique work; an unused Magnific card does not block another run. No paid live
generation was used as validation; ordinary tests use authored media and mock HTTP, and a
paid smoke test is explicitly opt-in.

## Rodin through fal

Issue #41 reuses the stored **fal** connection for Hyper3D Rodin V2.5. Choose a **Rodin 2.5**
model on a **Generate 3D** card. Direct Hyper3D credentials are not needed. These live aliases
were checked on 2026-10-27 against their public contracts and model-specific prices:

| Catalog model | Contract | Fixed output and estimated call price |
|---|---|---|
| `fal.rodin25` | [Standard text](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5/text-to-3d/api) | Gen-2.5-High, PBR, Auto mesh, GLB; $0.40 |
| `fal.rodin25-images` | [Standard images](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5/api) | Gen-2.5-High, PBR, Auto mesh, GLB; $0.40 |
| `fal.rodin25-fast` | [Fast text](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5/text-to-3d/fast/api) | Gen-2.5-Extreme-Low, Shaded, Auto mesh, GLB; $0.10 |
| `fal.rodin25-fast-images` | [Fast images](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5/fast/api) | Gen-2.5-Extreme-Low, Shaded, Auto mesh, GLB; $0.10 |

Published rates are [standard $0.40](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5)
and [fast $0.10](https://fal.ai/models/fal-ai/hyper3d/rodin/v2.5/fast) per generation.
The standard default High tier uses 500K triangles with Auto mesh; the fast default uses
20K triangles. The $0.80 HighPack surcharge and other tiers, custom mesh counts, formats,
texture modes and bounding-box controls are not offered. Requests explicitly pin the tier,
material, Auto mesh and GLB, omit add-ons, keep safety enabled, and disable advanced switches.
The catalog price is an estimate; a billable-unit header is not a fabricated dollar invoice.

Text models require a prompt of **1–1024 characters**. Image models take **one to five ordered
`images`** and an optional prompt up to 1024 characters. An absent/empty prompt lets Rodin
auto-describe the images. References must be actual PNG, JPEG or WebP, at most **1 MiB** and
**1024 pixels per axis**. Image models optionally preserve original alpha. Both families accept
an optional fixed numeric seed from **0 through 65535**; unset lets the provider choose, and a
fixed seed may repeat across variations. Complete escaped JSON plus every base64 data URI is
admitted before image codecs or encoding allocations; image requests have an 8 MiB allowance.
Unsupported fields or input roles fail before paid HTTP.

The queue uses the canonical `fal-ai/hyper3d/requests/<id>` status/result/cancel family.
The [queue contract](https://fal.ai/docs/documentation/model-apis/inference/queue) uses only
owner and app, even when generated endpoint schemas print a full alias in their path examples.
Accepted handles persist for resume, best-effort cancellation keeps its actual disposition,
and uncertain paid creates never replay.

Only **`model_mesh`** is downloaded. `model_meshes`, `textures` and preview URLs are sidecars
and are not fetched. Files must be on fal storage, without credentials or redirects. Rodin's
generic application/octet-stream metadata is admitted without trusting it as a mesh type;
actual bytes must pass packed-GLB validation, and the normal mesh decoder/viewer bounds remain.
The original GLB is retained for export. Embedded base-colour textures appear through the
existing viewer; external resource URIs remain refused. Standard examples exceed 30 MiB,
so these four aliases allow **256 MiB per result/total**, including saved handles. Other fal
models keep their original limits.

Execution requires native HTTP or an audited custom transport. Libraries and the app still
build for WebAssembly, but builtin browser HTTP refuses the no-redirect operation before
fetch. No live paid Rodin generation has been run. The ignored `rodin41_live_smoke` requires
`NODECRAFT_LIVE_RODIN=1`, `NODECRAFT_LIVE_RODIN_ACKNOWLEDGE_COST=1` and `FAL_KEY`; it would spend
$0.10 on one fast text-to-GLB call. Ordinary tests use authored offline media only.

## Topaz Precision through fal

Issue #37 reuses the `fal` adapter and stored fal key. On a Generate image card with one image
connected, select **Topaz Precision Standard V2 (fal)** (`fal.topaz-precision`). Its only model
control is **Upscale factor**, an integer 1–4, default two. The request fixes Standard V2, PNG,
no crop and the safety checker on; optional enhancement settings use the service defaults.
The card can retain text for switching models, but no prompt, seed or image-count field is sent.

Contracts and price were checked **2026-10-27** against the primary
[precision model page](https://fal.ai/models/topaz/upscale/image/precision),
[API](https://fal.ai/models/topaz/upscale/image/precision/api), and
[queue documentation](https://fal.ai/docs/documentation/model-apis/inference/queue).
The published charge is **0.08 USD per started 24 megapixels of output**. NodeCraft admits
one PNG/JPEG/WebP up to 1 MiB and 1024 pixels on each axis, so its largest result is 4096²
(16,777,216 pixels), always one block. Every variation is another separately quoted call.
Rotated/reflected EXIF inputs are refused; apply the orientation locally first. Other Topaz
models, fractional scales, direct credentials and video upscaling are outside this adapter.

Returned PNG geometry must equal the upright input geometry times the selected factor.
Expected dimensions survive saved handles and resume. Topaz alone allows up to **256 MiB**
for its single output; other fal aliases keep their existing limits. Complete original PNG
bytes enter history and project storage. No returned download carries the fal key or follows
a redirect. Ambiguous paid creates retain an unresolved charge and are never automatically
replayed; known local refusals send no paid request.

This model needs **native streaming asset storage**, as used by desktop projects and the
native CLI run path. Classic in-memory/browser project storage has a 16-MiB asset limit, so
those hosts refuse Topaz before submission rather than charge for an image they cannot save.
Library clients that call the native provider directly own retention of its bounded output.
The app and libraries still compile for WebAssembly; Topaz submission there is unavailable.

No paid live generation was performed. Offline tests use original procedural raster data,
including a result larger than 16 MiB through actual native RunHost history/save/reopen. The
ignored Topaz live smoke requires explicit cost acknowledgement and the fal key; it is never
run in CI.

## MiniMax video, speech and music through fal (#27)

Use the existing **fal** API key on a native desktop or CLI project with streamed asset
storage. These four current entries share Fal's queue, strict canonical saved handles,
no-redirect downloads and the rule that an ambiguous paid create never replays:

| Catalog entry | Supported request | Dated budget estimate |
|---|---|---|
| `fal.minimax-h3` | H3 text video, 5–15 integer seconds, 480P or 768P, generated native audio | $0.05/s at 480P; $0.06/s at 768P |
| `fal.minimax-h3-i2v` | H3 from one first frame and a prompt, same durations/resolutions | Same rates; no separate frame fee |
| `fal.minimax-speech28-hd` | Plain speech, stock voice, speed 0.5–2 and pitch -12–12 | $0.10/1000 characters; quote conservatively counts complete UTF-8 bytes |
| `fal.minimax-music3` | Music description plus editable lyrics, maximum 1–300 integer seconds | $0.002 per requested maximum second |

Contracts and prices checked 2026-10-28: [H3 text](https://fal.ai/models/minimax/h3/text-to-video/api),
[H3 first frame](https://fal.ai/models/minimax/h3/image-to-video/api),
[Speech 2.8 HD](https://fal.ai/models/fal-ai/minimax/speech-2.8-hd/api), and
[Music 3](https://fal.ai/models/minimax/music-3/api). Current H3 model-page rates supersede older
blog prices. These are budget estimates, not an observed invoice. The optional Fal billable-units
receipt remains separate evidence. Known speech text is conservatively priced at admission;
unknown upstream text stays unpriced until materialized and needs the ordinary partial-quote consent.

Video fixes safety on, prompt expansion off and URL delivery, and omits target audio, last frames,
reference video, 2K/4K upscale modes and H3 Max promotional tiers. A first frame must be upright
PNG/JPEG/WebP, 32–1024 pixels on each axis, at most 1 MiB and aspect ratio between 1:3 and 3:1.
These are local admission bounds. Prompts are limited locally to 8192 UTF-8 bytes. Optional fixed
seeds use a documented local u32 subset; the public schemas do not specify that as a vendor maximum.

Speech fixes URL-delivered **MP3, 32 kHz, mono, 128 kbit/s**, volume one and safety on. The four
stock voices are Wise Woman, Friendly Person, Deep Voice Man and Calm Woman. The 4096-byte plain
speech slice refuses long-pause `<#...#>` directives before payment; voice cloning, custom
pronunciation, normalization controls and native streaming speech are separate contracts. MP3
admission checks every frame extent, rate, channels, tag extent and a one-hour duration bound;
it does not promise to decode every audio sample or prove artistic quality.

Music 3 fixes **44.1 kHz, 16-bit stereo WAV**, 30 inference steps, guidance 1.7 and safety on.
Lyrics are a model-owned multiline setting, not an unsupported second connected text input.
Section tags must occupy their own lines; same-line words would be dropped by the model and
are refused locally. The initial tag is `[instrumental]`; users can replace it with lyrics.
Music descriptions are at most 8192 UTF-8 bytes and lyrics 16 KiB. The chosen duration is an upper
bound; the model may stop earlier. Returned duration/seed metadata is validated, and the complete
WAV must match its promised PCM settings and requested time bound.

All four entries allow one result up to **256 MiB**, also the aggregate cap. They require streamed
storage before paid I/O, including catalog aliases and deferred/inlined Technique steps. Classic
16 MiB browser/memory projects refuse locally rather than pay for a result they cannot retain;
direct WebAssembly submissions also refuse. Native recording, held results and persistence reuse
the existing worker conversion/sealing path. Legacy Fal model limits are unchanged. Authored
media/HTTP fixtures demonstrate client behavior; no paid request was used for implementation.

The ignored `minimax27_live_smoke` requires both `NODECRAFT_LIVE_MINIMAX=1` and
`NODECRAFT_LIVE_MINIMAX_ACKNOWLEDGE_COST=1`, plus `FAL_KEY`. Optional mode is `video`, `frame`,
`speech` or `music` (default): one eight-second music request estimates $0.016; one default
480P video request estimates $0.25. It was not run. Separate ignored local FFmpeg fixture
validation requires `NODECRAFT_MINIMAX27_FFMPEG`; that decoder check has no provider calls.

## Pika 2.5 through fal (#29)

Use the existing **fal** key and select **Pika 2.5 image to video (fal)**
(`fal.pika25-i2v`) on a Generate video card with a prompt and one image wired to
**first_frame**. Desktop projects and the native CLI support this model. Browser sessions and
classic asset storage refuse before consent or paid HTTP, including a model renamed in a custom
catalog and deferred/inlined Technique work. Unused canvas nodes do not block other runs.

The current alias is `fal-ai/pika/v2.5/image-to-video`, checked **2026-10-28** against fal's
[model/rates](https://fal.ai/models/fal-ai/pika/v2.5/image-to-video),
[API](https://fal.ai/models/fal-ai/pika/v2.5/image-to-video/api), and
[formal schema](https://fal.ai/api/openapi/queue/openapi.json?endpoint_id=fal-ai/pika/v2.5/image-to-video).
The catalog fixes **720p** and offers **5 or 10 seconds**. The published price is **$0.25 for
5 seconds**, doubled for 10 seconds; the quote reserves **$0.05 per requested second**.
A variation is another separately quoted request. This estimate is not a receipt: optional fal
billable-unit evidence remains separate from money, and uncertain submissions retain their
reservation. No live paid generation was performed for this change.

The request has exactly `prompt`, `image_url`, `resolution="720p"` and integer `duration`.
NodeCraft requires a nonempty prompt of at most **2048 characters** and exactly one upright,
static **PNG/JPEG/WebP**, at most **1 MiB and 1024 pixels per side**. These are conservative local
limits, not published Pika service limits. Original image bytes are checked with the actual
codec before payment; EXIF rotation/reflection and animation refuse. Complete escaped JSON plus
the encoded image is bounded before decoding or base64 allocation. Resolution, negative prompt,
seed, frame rate, audio, safety and output-count controls are not exposed or sent. The service's
other defaults apply; the absence of a safety field is not a claim about moderation.

**Keyframes (#1061).** **Pika 2.5 keyframes (fal)** (`fal.pika25-keyframes`,
`fal-ai/pika/v2.5/pikaframes`, checked **2026-11-06** against fal's
[model/rates](https://fal.ai/models/fal-ai/pika/v2.5/pikaframes),
[API](https://fal.ai/models/fal-ai/pika/v2.5/pikaframes/api) and
[formal schema](https://fal.ai/api/openapi/queue/openapi.json?endpoint_id=fal-ai/pika/v2.5/pikaframes))
takes a prompt and **2 to 5** images wired to **keyframes**, in order, under the same image
limits as the first frame. Its one setting is the whole clip's length, **5 to 25 seconds**,
split across the transitions in whole seconds (the first ones a second longer when it doesn't
divide). fal bills "$0.05 for 720p" a second with a 5-second minimum; the catalog fixes 720p and
starts at 5 seconds, so the quote of **$0.05 per second** is exact. The request has exactly
`prompt`, `image_urls`, `transitions` (each a `duration`) and `resolution="720p"`; per-transition
prompts, negative prompt and seed aren't sent. Results are admitted up to 26 seconds.

**Not offered.** Pika text-to-video: fal's v2.2 model was removed on 2026-10-29 and v2.5 has
none (checked 2026-11-06). Pikaframes v2.2 was removed the same day. Effects, the separate
native Pika API and other Pika 2.2 models are outside this scope.
The native service uses a separate credential/protocol; it is not configured with a fal key.

The [fal queue contract](https://fal.ai/docs/api-reference/inference-api/queue/submit-path)
uses `fal-ai/pika/requests/<id>` for status, result and best-effort cancellation. Saved handles
retain the full model alias and resume the same task without another paid POST. Ambiguous creates
never replay. Result failures retain accepted handles; cancelling does not promise a refund.

One MP4 result is admitted at **256 MiB per file and in total**, scoped to this alias. Existing
fal aliases retain their limits. The shared structural MP4 checks remain, with Pika-only local
limits on movie/track timing (positive and at most **11 seconds**, a conservative envelope for
the longest offered request), positive display geometry within **4096 pixels per side and
16,777,216 pixels**, at most **256 KiB movie metadata**, **4096 boxes** and **16 levels**.
Declared MIME, byte size and dimensions must agree with the downloaded bytes. These are bounded
container checks, not proof of full decoding or generated content quality.

For a **new paid submission**, NodeCraft's lower-only `Limits` API must retain that complete
output envelope: 4096×4096 axis budgets, 16,777,216 pixels, 256 MiB individual/aggregate and
256 KiB metadata. Any reduction in those six output fields refuses locally, before codecs,
HTTP or delivery uncertainty, even when the first frame fits. This conservative client policy
avoids inventing an exact 720p aspect tuple or minimum encoded size the schema does not publish;
it does not mean a video will use the whole budget. Input, request and text budgets may still
be lowered. Existing saved handles continue to use the intersection with current limits while
polling/downloading; this admission rule never widens a resumed result's budget.

Downloads carry no API key and refuse redirects. They use the existing HTTPS fal.media
allowlist, plus the exact public `https://storage.googleapis.com/falserverless/` bucket shown in
the formal Pika schema. The latter exception is scoped to Pika and the existing Recraft models:
no other bucket, credentials, query, port, encoded path or traversal is admitted.

Large result conversion, hashing and sealing reuse the native runtime workers; the UI adopts
sealed receipts. Held-result persistence/retry and journal resume retain complete original bytes.
Offline tests drive the actual RunHost through consent, large MP4 history, held retry, restart
resume and save/close/reopen with exactly one paid create. The procedural blue-and-gold fixture
was authored locally with FFmpeg; it is **not Pika output**. The ignored `pika29_live_smoke` test
requires `NODECRAFT_LIVE_PIKA=1`, `NODECRAFT_LIVE_PIKA_COST=0.25USD` and `FAL_KEY`; it is compiled
but never run by ordinary CI.


## HeyGen through fal (#43)

Choose **HeyGen Photo Avatar 4 (fal)** (`fal.heygen-avatar4`) on a Generate video card
and wire one photo to **portrait** and supplied PCM WAV to **speech**. The request fixes
stable talking style,720p,16:9, captions off and the safety checker on. The photo should
contain a clear face; NodeCraft does not perform face detection. Text retained on the card
is not sent to TTS. Stock avatars, voice identifiers, background/expression controls and
native direct HeyGen credentials are outside this integration.

For existing video, choose **HeyGen Lip sync Speed (fal)** (`fal.heygen-lipsync-speed`)
or **HeyGen Lip sync Precision (fal)** (`fal.heygen-lipsync-precision`). Wire **video** and
**speech**. Dynamic duration and captions stay off. **Remove source music** and
**Enhance replacement speech** are the two documented toggles, initially off. Title,
partial timing and safety-checker fields are not invented. The provider's other defaults
apply; no absence of a safety field promises unmoderated generation.

The three current aliases are `fal-ai/heygen/avatar4/image-to-video`,
`fal-ai/heygen/v3/lipsync/speed` and `fal-ai/heygen/v3/lipsync/precision`. Primary
[photo](https://fal.ai/models/fal-ai/heygen/avatar4/image-to-video/api),
[Speed](https://fal.ai/models/fal-ai/heygen/v3/lipsync/speed/api) and
[Precision](https://fal.ai/models/fal-ai/heygen/v3/lipsync/precision/api) schemas and prices
were checked **2026-10-28**. Published rates are **USD 0.10, USD 0.05 and USD 0.10 per output
second**, respectively. They do not establish strict output-duration or rounding guarantees. Re-checked 2026-11-06 (#1062): each page still reads "Billed per second of output video"
($0.1000/s, $0.0500/s, $0.1000/s), and none says how the output's length follows from the
inputs (lip sync allows `enable_dynamic_duration` "to match the new audio") or how it is
rounded, so the consent gate stays.
Quotes therefore remain **unknown/by usage USD** and require explicit consent to one
unpriced job. A measured input length is not a monetary ceiling; finite money budgets
cannot establish that an unknown price fits. No currency invoice is invented.

Client input limits are one upright static PNG/JPEG/WebP up to **1 MiB and 1024 pixels per
axis**, supplied **PCM WAV up to 1 MiB and 10 seconds**, and for lip sync a complete
**MP4 up to 16 MiB, 1280×720 and 10 seconds**. Missing clocks or movie/media clocks differing
by more than 100 ms refuse. These are conservative client policies, not published service
limits or full video-decoding guarantees. Complete escaped JSON plus both data URIs fits
**32 MiB** before codecs/base64 allocations. Larger input/request quotas are scoped to
HeyGen; existing fal models keep their original caps.

One MP4 output must have positive clocks within **11 seconds**, positive display geometry
within **4096 pixels per axis/16,777,216pixels**, at most **256 MiB per file and aggregate**,
**256 KiB movie metadata**, 4096 boxes and 16 levels. Declared MIME, dimensions and size must
agree with the downloaded original. New paid submissions require these complete default
response/output budgets (including 2 MiB response metadata); reducing them refuses locally
before codec work or HTTP. Input/request/text/codec budgets may still be lowered when
inputs fit. Saved handles intersect current limits when polling; they never widen them.

Use a desktop project or native CLI host with streamed asset storage. Browser and Classic
in-memory sessions refuse before payment, including custom model ids and deferred Technique
work. Unused cards do not block other runs. Queue routes stay at `fal-ai/heygen/requests/<id>`;
accepted task handles resume without another paid POST. Ambiguous creates are never replayed.
Downloads use credential-free, redirect-free HTTPS fal.media origins. Disabled-caption
sidecars are ignored and never fetched. Cancellation remains best effort with no refund promise.

Large originals use shared worker hashing/sealing and lightweight UI adoption. History,
held retry, journal resume and save/close/reopen keep the original bytes. Ordinary tests use
original procedural photos/audio and the existing authored blue-and-gold MP4 fixture;
these are not HeyGen output or proof of live avatar quality. No paid generation or inference
probe was performed. The ignored live smoke requires explicit acknowledgement of unknown
cost, a fal key and user-supplied photo/video plus WAV paths; it never runs in ordinary CI.
