use super::*;
pub(super) struct File {
    pub url: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub duration_ms: Option<u64>,
}
fn delivery(s: &str, key: &Secret, model: Model) -> Result<(), ProviderError> {
    if s.contains(key.expose()) {
        return Err(malformed("fal output URL refused or redacted"));
    }
    if (model.recraft() || model.pika()) && recraft_bucket(s) {
        return Ok(());
    }
    storage(s)
}
/// Recraft and Pika formal examples use this exact fal-owned public GCS bucket.
/// Keep this exception local to these models; URL normalization must not broaden it.
fn recraft_bucket(s: &str) -> bool {
    let Some(path) = s.strip_prefix("https://storage.googleapis.com/falserverless/") else { return false };
    s.len() <= 4096
        && !path.is_empty()
        && path.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'-' | b'_'))
        && path.split('/').all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}
/// Whether `s` is a link to fal's file storage.
pub(super) fn storage(s: &str) -> Result<(), ProviderError> {
    if s.len() > 4096 || s.bytes().any(|b| b.is_ascii_control() || b == b'\\') {
        return Err(malformed("fal output URL refused or redacted"));
    }
    let u = url::Url::parse(s).map_err(|_| malformed("fal output URL invalid"))?;
    let host = u.host_str().unwrap_or_default();
    // Check raw authority as well: URL normalization removes an explicit default port.
    let authority = s.strip_prefix("https://").and_then(|s| s.split('/').next()).ok_or_else(|| malformed("fal output scheme refused"))?;
    if authority != host
        || u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
        || u.fragment().is_some()
        || !(host == "fal.media" || host.ends_with(".fal.media"))
        || !host
            .split('.')
            .all(|s| !s.is_empty() && s.len() <= 63 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !s.starts_with('-') && !s.ends_with('-'))
    {
        return Err(malformed("fal output origin refused"));
    }
    Ok(())
}
/// Which images fal's safety checker withheld, from `has_nsfw_concepts`: one flag per image in the
/// FLUX models' results. Empty when it is missing or isn't a short list of flags.
fn flagged(root: &json::Object<'_>) -> Vec<bool> {
    root.get("has_nsfw_concepts").filter(|raw| raw.get().len() <= 256).and_then(|raw| serde_json::from_str(raw.get()).ok()).unwrap_or_default()
}
/// Why fal refused or failed a request, safe to show, and the kind it means when the HTTP status
/// alone would mislead.
pub(super) struct Reason {
    pub kind: Option<ErrorKind>,
    pub text: String,
}
/// fal's `detail`: a message, or a list of errors in a model's input (`{loc, msg, type}`), whose
/// `input` repeats what was sent and is never read out.
pub(super) fn reason(r: &HttpResponse, key: &Secret) -> Option<Reason> {
    use serde_json::Value;
    let body: Value = serde_json::from_slice(&r.body).ok()?;
    let said = |text: &str| crate::reason::said(text, |t| crate::reason::repeats(t, key.expose()));
    if let Some(entries) = body.get("detail").and_then(Value::as_array) {
        // The content filter's verdict matters more than any other entry.
        let policy = |entry: &&Value| entry.get("type").and_then(Value::as_str) == Some(POLICY);
        if let Some(entry) = entries.iter().take(32).find(policy) {
            return Some(Reason { kind: Some(ErrorKind::BlockedContent), text: said(&crate::reason::field_error(entry).unwrap_or_default()) });
        }
    }
    let text = crate::reason::detail(&body)?;
    let lower = text.to_ascii_lowercase();
    // An account without credit is locked: a 403, which otherwise means the key.
    let kind = (r.status == 403 && (lower.contains("balance") || lower.contains("user is locked"))).then_some(ErrorKind::Budget);
    Some(Reason { kind, text: said(&text) })
}
/// fal's error type for a prompt or input its content filter refused.
const POLICY: &str = "content_policy_violation";
/// Whether the queue turned a request away without taking it: a wrong or locked key, an unknown
/// model, or too many requests, with fal's `{"detail": "…"}`. A request the queue takes always
/// gets a request id, so one of these replies names no job. A 422 is not one: fal may charge for
/// input a model refuses. Nor is a 5xx, a redirect or any other body.
pub(super) fn refused_create(r: &HttpResponse) -> bool {
    matches!(r.status, 401 | 403 | 404 | 429)
        && crate::reason::json(&r.body).is_some_and(|body| crate::reason::text(&body, &["detail"]).is_some() && body.get("request_id").is_none())
}
/// A finished job's failure, from the status reply's `error` and `error_type`.
pub(super) fn failed(error: &str, kind: &str, key: &Secret) -> ProviderError {
    let said = crate::reason::said(if error.trim().is_empty() { kind } else { error }, |text| crate::reason::repeats(text, key.expose()));
    let (kind, what) =
        if kind == POLICY { (ErrorKind::BlockedContent, "fal refused the prompt or an input") } else { (ErrorKind::JobFailed, "fal couldn't make the result") };
    ProviderError::new(kind, format!("{}; it may have been billed", crate::reason::because(what, &said)))
}
pub(super) fn outputs(b: &[u8], r: Record, l: Limits, key: &Secret) -> Result<Vec<File>, ProviderError> {
    let root = json::parse(b, l)?;
    if root.get("error").is_some_and(|v| v.get() != "null") {
        return Err(malformed("fal result contains an error instead of a complete output"));
    }
    let duration_ms = if r.model == Model::MiniMaxSpeech {
        let n = root
            .optional_u64("duration_ms")?
            .filter(|n| *n > 0 && *n <= u64::from(r.duration_ms))
            .ok_or_else(|| malformed("MiniMax speech duration missing or refused"))?;
        Some(n)
    } else if r.model == Model::MiniMaxMusic {
        let seed: serde_json::Number = serde_json::from_str(root.get("seed").ok_or_else(|| malformed("MiniMax music seed missing"))?.get())
            .map_err(|_| malformed("MiniMax music seed refused"))?;
        if !seed.is_i64() && !seed.is_u64() {
            return Err(malformed("MiniMax music seed must be an integer"));
        }
        let n: f64 = serde_json::from_str(root.get("duration").ok_or_else(|| malformed("MiniMax music duration missing"))?.get())
            .map_err(|_| malformed("MiniMax music duration refused"))?;
        if !n.is_finite() || n <= 0. || n > f64::from(r.duration_ms) / 1000. {
            return Err(malformed("MiniMax music duration exceeds requested bound"));
        }
        Some((n * 1000.).ceil() as u64)
    } else {
        None
    };
    let name = match r.model {
        Model::MiniMaxText | Model::MiniMaxFrames => "video",
        Model::MiniMaxSpeech | Model::MiniMaxMusic => "audio",
        Model::RecraftImage
        | Model::RecraftVector
        | Model::Image
        | Model::Styled
        | Model::QwenImage
        | Model::QwenEdit
        | Model::GrokImage
        | Model::GrokEdit
        | Model::Photon
        | Model::Ideogram => "images",
        Model::RodinText | Model::RodinImages | Model::RodinFastText | Model::RodinFastImages => "model_mesh",
        Model::Train => "diffusers_lora_file",
        Model::HeygenAvatar
        | Model::HeygenSpeed
        | Model::HeygenPrecision
        | Model::Pika
        | Model::PikaFrames
        | Model::Wan3Text
        | Model::Wan3Frames
        | Model::GrokText
        | Model::GrokFrames
        | Model::Video
        | Model::Frames
        | Model::Speech
        | Model::RayText
        | Model::RayFrames
        | Model::LtxText
        | Model::LtxFrames => "video",
        Model::Audio => "audio",
        Model::HunyuanText | Model::HunyuanImage | Model::HunyuanSketch | Model::Mesh => "model_glb",
        Model::Upscale | Model::RemoveBackground | Model::Topaz => "image",
    };
    // Multiple model envelopes or unexpected top-level media cannot be filtered away.
    if matches!(r.model, Model::RayText | Model::RayFrames) && root.get("exr_file").is_some_and(|v| v.get() != "null") {
        return Err(malformed("Luma returned an unrequested EXR sidecar"));
    }
    for k in ["images", "video", "audio", "model_glb", "model_mesh", "image", "diffusers_lora_file"] {
        if k != name && root.get(k).is_some() {
            return Err(malformed("fal conflicting output envelopes"));
        }
    }
    let raw = root.get(name).ok_or_else(|| malformed("fal required output missing"))?;
    let flagged = if matches!(r.model, Model::Image | Model::Styled) { flagged(&root) } else { Vec::new() };
    let mut records = Vec::new();
    reserve(&mut records, 4)?;
    if r.model.images() {
        records = json::files(raw)?;
        if records.len() > usize::from(r.requested) {
            return Err(malformed("fal image count exceeds requested count"));
        }
        // fal returns a black picture for each image its safety checker withheld. A list of any
        // other length says nothing about these images, so a paid one is never lost over it.
        if flagged.len() == records.len() {
            let mut kept = flagged.iter().map(|withheld| !withheld);
            records.retain(|_| kept.next().unwrap_or(true));
            if records.is_empty() {
                return Err(ProviderError::new(
                    ErrorKind::BlockedContent,
                    "fal's safety checker withheld the image; change the prompt and run again. It may have been billed",
                ));
            }
        }
    } else {
        records.push(raw);
    }
    let mut out = Vec::new();
    reserve(&mut out, records.len())?;
    let mut declared = 0u64;
    let mut pixels = 0u64;
    for raw in records {
        let f = json::object(raw.get())?;
        let url = f.text("url")?;
        delivery(&url, key, r.model)?;
        if r.model == Model::Train {
            // Only the link is kept, so the weights' size and type are fal's; the link must be
            // one a descriptor may hold.
            if !nodecraft_media::style::plain_https(&url) {
                return Err(malformed("fal trained weights link carries a query or fragment"));
            }
            out.push(File { url: url.into_owned(), mime: None, size: None, width: None, height: None, duration_ms: None });
            continue;
        }
        // A clip's generic `application/octet-stream` declares nothing; its bytes are still
        // checked as MP4 after download.
        let mime = f.optional_text("content_type")?.filter(|m| !((r.model.video() || r.model.rodin() || r.model.minimax()) && m == "application/octet-stream"));
        if mime.as_ref().is_some_and(|s| s.len() > 128) {
            return Err(malformed("fal MIME too long"));
        }
        // Names are not routing or media authority, but malformed typed metadata still refuses.
        let _ = f.optional_text("file_name")?;
        let size = f.optional_u64("file_size")?;
        if let Some(n) = size {
            declared = declared.checked_add(n).ok_or_else(|| malformed("fal declared size overflow"))?;
            if n == 0 || n > l.output_bytes as u64 || declared > l.total_output_bytes as u64 {
                return Err(malformed("fal declared outputs exceed quota"));
            }
        }
        let width = f.optional_u64("width")?;
        let height = f.optional_u64("height")?;
        if matches!(r.model, Model::Image | Model::Styled) && (width.is_none() || height.is_none()) {
            return Err(malformed("fal image dimensions required"));
        }
        if width.is_some_and(|n| n == 0 || n > u64::from(l.output_width)) || height.is_some_and(|n| n == 0 || n > u64::from(l.output_height)) {
            return Err(malformed("fal declared geometry exceeds quota"));
        }
        if let (Some(w), Some(h)) = (width, height) {
            pixels = w
                .checked_mul(h)
                .and_then(|n| pixels.checked_add(n))
                .filter(|n| *n <= l.total_pixels)
                .ok_or_else(|| malformed("fal declared aggregate geometry exceeds quota"))?;
        }
        let allowed: &[&str] = match r.model {
            Model::MiniMaxText | Model::MiniMaxFrames => &["video/mp4"],
            Model::MiniMaxSpeech => &["audio/mpeg"],
            Model::MiniMaxMusic => &["audio/wav"],
            Model::Image | Model::Styled | Model::Upscale | Model::RemoveBackground | Model::Topaz => &["image/png"],
            Model::RecraftVector => &[nodecraft_media::svg::MIME],
            Model::RecraftImage | Model::QwenImage | Model::QwenEdit | Model::GrokImage | Model::GrokEdit | Model::Photon | Model::Ideogram => {
                &["image/png", "image/jpeg", "image/webp"]
            }
            Model::HeygenAvatar
            | Model::HeygenSpeed
            | Model::HeygenPrecision
            | Model::Pika
            | Model::PikaFrames
            | Model::Wan3Text
            | Model::Wan3Frames
            | Model::GrokText
            | Model::GrokFrames
            | Model::Video
            | Model::Frames
            | Model::Speech
            | Model::RayText
            | Model::RayFrames
            | Model::LtxText
            | Model::LtxFrames => &["video/mp4"],
            Model::Audio => &["audio/wav"],
            Model::RodinText
            | Model::RodinImages
            | Model::RodinFastText
            | Model::RodinFastImages
            | Model::HunyuanText
            | Model::HunyuanImage
            | Model::HunyuanSketch
            | Model::Mesh => &["model/gltf-binary"],
            Model::Train => return Err(malformed("fal trained weights are never downloaded")),
        };
        if mime.as_deref().is_some_and(|s| !allowed.contains(&s)) {
            return Err(malformed("fal output category/MIME refused before download"));
        }
        out.push(File { url: url.into_owned(), mime: mime.map(|s| s.into_owned()), size, width, height, duration_ms });
    }
    Ok(out)
}
/// The units fal says it billed the request (#437), from the `X-Fal-Billable-Units` header of the
/// authenticated result fetch; only fal's API answers it, never the media CDN. The header is
/// optional evidence: absent, repeated, oversized or not a plain decimal, it is left out and the
/// result is kept. https://fal.ai/docs/documentation/model-apis/common-parameters#response-headers
pub(super) fn billable_units(r: &HttpResponse) -> Option<BillableUnits> {
    let mut values = r.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("x-fal-billable-units")).map(|(_, value)| value);
    let (Some(value), None) = (values.next(), values.next()) else { return None };
    // HTTP allows spaces and tabs around a field value.
    let value = value.trim_matches([' ', '\t']);
    if value.len() > 32 {
        return None;
    }
    BillableUnits::parse(value).ok()
}
