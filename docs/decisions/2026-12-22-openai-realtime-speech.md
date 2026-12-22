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
- **Limits come from what a request can make.** At the slowest speed the longest accepted
  text can take nearly an hour to read, so a session may take an hour and a file 256 MiB, the most the run engine
  takes for one result. Reaching either keeps what arrived. Where a project can't save more than
  16 MiB, speech that may be larger is refused before it is paid for.
- **Half a paid reading is kept, and never passes for a whole one.** `Completed.cut_short` carries
  the reason. The run host holds such a result beside the other held results (#369), so a person
  decides whether it is good enough and no later paid step runs on it. The command line and the HTTP
  server have no held results to come back to, so they record it, report `cut_short` and end the
  run as failed. The alternative, failing the job, threw away sound that was already charged.
- **Speech stopped by the content filter is not handed on**, whatever arrived before it.
- **TLS as everywhere else.** The socket uses the platform's TLS and certificates, as the HTTP
  transport does: native-tls on Windows and macOS, rustls with the platform verifier on Linux. All
  three crates were already in the dependency tree. It does not use an HTTP proxy.
