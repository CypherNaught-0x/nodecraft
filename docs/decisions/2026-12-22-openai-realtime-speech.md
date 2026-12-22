## 2026-12-22 · OpenAI speech moves to the Realtime API

- **The replacement is the one OpenAI names.** OpenAI's
  [deprecation page](https://developers.openai.com/api/docs/deprecations) shuts every
  `/v1/audio/speech` model down on 2027-01-06 and lists `gpt-realtime-2.1-mini`, which only the
  Realtime API runs. This supersedes the part of `2026-10-24-openai-audio-file-api.md` that left
  Realtime out.
- **One session, one response.** The adapter opens a WebSocket, sets the voice and speed, asks for
  one response outside any conversation, collects the audio and closes. No microphone, turns or
  tools. It stays a synchronous submit, so the run engine is unchanged.
- **Paid starts at `response.create`.** A connection costs nothing, so everything before it is a
  safe refusal. After it, only a documented refusal that made nothing releases the charge.
- **A chat model reads the text.** OpenAI says the words may not match exactly. The instructions
  tell it to read the message word for word and not to answer it; the model's description and the
  docs warn about it. The three voices it lacks are dropped in the change review, never mapped to
  a similar one.
- **Texts of up to 1,000 bytes are held to 4,096 output tokens**, over three minutes of audio, so
  their most possible price is small. Longer ones use the model's own limit: cutting a paid reading
  off in the middle would be worse than a high upper bound.
- **TLS as everywhere else.** The socket uses the platform's TLS and certificates, as the HTTP
  transport does: native-tls on Windows and macOS, rustls with the platform verifier on Linux. All
  three crates were already in the dependency tree. It does not use an HTTP proxy.
