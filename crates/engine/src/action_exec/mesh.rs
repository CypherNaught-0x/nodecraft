//! Convert 3D (#111): decodes the connected model within the media limits and writes it as GLB
//! or OBJ, or geometry-only binary STL, staged like any other action result.
use super::storage::Unread;
use super::{LocalActions, Step, word};
use nodecraft_format::PreviewReadError;
use nodecraft_media::{MeshFormat, MeshLimits, decode_mesh, encode_glb, encode_obj, encode_stl};
use nodecraft_types::{AssetRef, MediaMeta, ParamValues, Value};
use std::sync::PoisonError;

impl LocalActions {
    /// The bytes of the model `value` names: one of the project's, or one an earlier action in
    /// this run made.
    pub(super) fn model_bytes(&self, value: Option<&Value>, step: &Step<'_>) -> Result<Vec<u8>, String> {
        self.media_bytes(value, "3D model", step)
    }

    /// The bytes of the media `value` names (a `noun`, for messages): one of the project's, or
    /// one an earlier action in this run made.
    pub(super) fn media_bytes(&self, value: Option<&Value>, noun: &str, step: &Step<'_>) -> Result<Vec<u8>, String> {
        self.check_step(step)?;
        let Some(Value::Media(source)) = value else { return Err(format!("connect a {noun} first")) };
        self.input_bytes(source, step).map_err(|unread| {
            unread.reason(|error| match error {
                PreviewReadError::Missing => format!("the input {noun} isn't in this project"),
                PreviewReadError::TooLarge => format!("the input {noun} is too large to read"),
                _ => format!("the input {noun} can't be read"),
            })
        })
    }

    /// The bytes of `source`: staged by an earlier action in this run, in memory, or stored.
    pub(super) fn input_bytes(&self, source: &AssetRef, step: &Step<'_>) -> Result<Vec<u8>, Unread> {
        let charge = |bytes: usize| self.charge_work(u64::try_from(bytes).unwrap_or(u64::MAX)).map_err(Unread::Step);
        if let Some(staged) = self.staged.lock().unwrap_or_else(PoisonError::into_inner).get(&source.hash) {
            charge(staged.len())?;
            return Ok(staged.to_vec());
        }
        if let Some(resident) = self.assets.get(&source.hash) {
            charge(resident.len())?;
            return Ok(resident.to_vec());
        }
        let input = self.assets.preview_read(source).map_err(Unread::Input)?;
        self.charge_work(input.byte_len()).map_err(Unread::Step)?;
        self.read_stored(&input, step)
    }

    pub(super) fn convert_mesh(&self, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        let format = match word(params, "format")? {
            "glb" => MeshFormat::Glb,
            "obj" => MeshFormat::Obj,
            "stl" => MeshFormat::Stl,
            other => return Err(format!("{other} isn't a 3D format NodeCraft writes")),
        };
        let bytes = self.model_bytes(inputs.first(), step)?;
        let _turn = self.turn(step)?;
        let mesh = decode_mesh(&bytes, &MeshLimits::default()).map_err(|e| format!("the input model can't be read: {e}"))?;
        let encoded = match format {
            MeshFormat::Obj => encode_obj(&mesh),
            MeshFormat::Stl => encode_stl(&mesh, nodecraft_format::MAX_ASSET_BYTES),
            _ => encode_glb(&mesh),
        }
        .map_err(|e| format!("the model can't be written: {e}"))?;
        if encoded.len() > nodecraft_format::MAX_ASSET_BYTES {
            return Err(format!("the converted model is larger than {} MiB", nodecraft_format::MAX_ASSET_BYTES / (1024 * 1024)));
        }
        let hash = self.staged.lock().unwrap_or_else(PoisonError::into_inner).insert(&encoded).map_err(|e| e.message)?;
        let mime = format.mime().parse().map_err(|_| "the 3D format has no media type".to_owned())?;
        let info = mesh.info();
        let vertices =
            if format == MeshFormat::Stl { info.triangles.checked_mul(3).and_then(|n| u32::try_from(n).ok()) } else { u32::try_from(info.vertices).ok() };
        let meta = MediaMeta { vertices, triangles: u32::try_from(info.triangles).ok(), ..MediaMeta::default() };
        Ok(Value::Media(AssetRef { hash, mime, meta }))
    }
}
