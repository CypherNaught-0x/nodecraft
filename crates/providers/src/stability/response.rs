use super::*;
use crate::{HttpResponse, Output};
use serde::Deserialize;

pub(super) fn transport(error: ProviderError) -> ProviderError {
    crate::reason::lost(error, "Stability AI", "prior processing or billing may be uncertain")
}
pub(super) fn bounds(reply: &HttpResponse, cap: usize) -> Result<(), ProviderError> {
    let large = || malformed("Stability AI's reply is larger than NodeCraft accepts");
    let cut = || malformed("Stability AI's reply doesn't have the length it says");
    if reply.body.len() > cap || reply.headers.len() > 128 {
        return Err(large());
    }
    let mut bytes = 0usize;
    let mut length = None;
    for (name, value) in &reply.headers {
        bytes = bytes.checked_add(name.len()).and_then(|n| n.checked_add(value.len())).filter(|n| *n <= METADATA).ok_or_else(large)?;
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || value.len() > 20 || !value.bytes().all(|c| c.is_ascii_digit()) {
                return Err(cut());
            }
            length = Some(value.parse::<usize>().map_err(|_| cut())?);
        }
    }
    if length.is_some_and(|length| length != reply.body.len()) {
        return Err(cut());
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    id: String,
    name: String,
    errors: Vec<String>,
}
/// Only a bounded, documented error envelope clears paid-send evidence. Never a 5xx or redirect.
pub(super) fn refusal(reply: &HttpResponse) -> Option<ErrorKind> {
    refused(reply).map(|(kind, _)| kind)
}
fn refused(reply: &HttpResponse) -> Option<(ErrorKind, String)> {
    if !matches!(reply.status, 400 | 401 | 402 | 403 | 413 | 422 | 429) || reply.body.len() > METADATA {
        return None;
    }
    let value: Refusal = serde_json::from_slice(&reply.body).ok()?;
    if value.id.is_empty()
        || value.id.len() > 128
        || value.name.is_empty()
        || value.name.len() > 128
        || value.errors.is_empty()
        || value.errors.len() > 32
        || value.errors.iter().any(|s| s.is_empty() || s.len() > 8192)
    {
        return None;
    }
    let kind = match reply.status {
        400 | 413 | 422 => Some(ErrorKind::UnsupportedInput),
        401 => Some(ErrorKind::Auth),
        402 => Some(ErrorKind::Budget),
        403 if value.name == "content_moderation" => Some(ErrorKind::BlockedContent),
        429 => Some(ErrorKind::RateLimited),
        _ => None,
    }?;
    Some((kind, value.errors.join("; ")))
}
/// An error for any status but `wanted`, with Stability AI's own reasons when it gave them.
/// `about` is the request the reply answers.
pub(super) fn status(reply: &HttpResponse, wanted: u16, key: &Secret, about: About) -> Result<(), ProviderError> {
    if reply.status == wanted {
        return Ok(());
    }
    let mut error = match refused(reply) {
        Some((kind, errors)) => {
            let what = if kind == ErrorKind::BlockedContent { "Stability AI's content filter refused the request" } else { "Stability AI refused the request" };
            let why = crate::reason::said(&errors, |text| text.contains(key.expose()));
            let said = about
                .refused("Stability AI", reply.status, &why)
                .unwrap_or_else(|| crate::reason::because(&format!("{what} (HTTP {})", reply.status), &why));
            ProviderError::new(kind, said)
        }
        None => {
            let kind = if (200..300).contains(&reply.status) { ErrorKind::Malformed } else { ProviderError::from_status(reply.status, b"").kind };
            let said = about
                .refused("Stability AI", reply.status, "")
                .unwrap_or_else(|| format!("the Stability AI request failed (HTTP {}); it may have been billed", reply.status));
            ProviderError::new(kind, said)
        }
    };
    error.retry_after_ms = reply
        .header("retry-after")
        .filter(|value| value.len() <= 16)
        .and_then(|value| value.trim().parse::<u64>().ok())
        .and_then(|seconds| seconds.checked_mul(1000))
        .filter(|n| *n <= 3_600_000);
    Err(error)
}
pub(super) fn media(reply: HttpResponse, model: Model, duration: Option<u16>) -> Result<Completed, ProviderError> {
    if reply.headers.iter().any(|(name, value)| name.eq_ignore_ascii_case("finish-reason") && value != "SUCCESS") {
        return Err(ProviderError::new(
            ErrorKind::BlockedContent,
            "Stability AI's content filter withheld the result; change the prompt and run again. It may have been billed",
        ));
    }
    let sniffed = nodecraft_media::sniff(&reply.body).ok_or_else(|| malformed("Stability AI sent a file that isn't media"))?;
    let expected = match model {
        Model::Core => {
            if !matches!(sniffed.mime, "image/png" | "image/jpeg" | "image/webp") {
                return Err(malformed("Stability AI sent a file that isn't an image"));
            }
            let limits = nodecraft_media::Limits { max_input_bytes: IMAGE_BYTES as u64, max_width: 4096, max_height: 4096, max_alloc: 128 * MIB as u64 };
            drop(nodecraft_media::decode_image(&reply.body, &limits).map_err(|_| malformed("Stability AI sent an image that can't be read"))?);
            sniffed.mime
        }
        Model::Audio => {
            if sniffed.mime != "audio/wav" {
                return Err(malformed("Stability AI sent a file that isn't WAV audio"));
            }
            wav::validate(&reply.body, duration)?;
            "audio/wav"
        }
        Model::Mesh => {
            if sniffed.mime != "model/gltf-binary" {
                return Err(malformed("Stability AI sent a file that isn't a GLB model"));
            }
            drop(
                nodecraft_media::decode_mesh(&reply.body, &nodecraft_media::MeshLimits { max_input_bytes: MESH_BYTES, ..Default::default() })
                    .map_err(|_| malformed("Stability AI sent a 3D model that can't be read"))?,
            );
            "model/gltf-binary"
        }
    };
    let mut types = reply.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if let Some((_, mime)) = types.next()
        && (mime.split(';').next().map(str::trim) != Some(expected) || types.next().is_some())
    {
        return Err(malformed("Stability AI sent a file that doesn't match its type"));
    }
    Ok(Completed::new(vec![Output::Bytes { mime: expected.into(), bytes: reply.body.into() }]))
}
