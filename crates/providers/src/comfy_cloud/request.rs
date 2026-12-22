//! What NodeCraft sends Comfy Cloud: the checked workflow, its inputs as assets, the idempotency key.
use super::*;
use crate::JobInput;
use crate::comfyui::{MAX_CARD_TEXT_BYTES, card_values, keep_card_outputs, split_target, template, uuid_from};
use nodecraft_comfy::{ApiWorkflow, ComfyError, InputKind, InputValue};
use serde_json::{Map, Value};

/// The `Idempotency-Key` for a job: a UUID derived from its key, so every retry presents the same one.
pub(super) fn idempotency_key(job_key: &str) -> String {
    uuid_from(&format!("nodecraft-comfy-cloud\u{0}{job_key}"))
}

fn comfy_error(e: ComfyError) -> ProviderError {
    let kind = match e {
        ComfyError::TooLarge { .. } | ComfyError::Malformed { .. } => ErrorKind::Malformed,
        _ => ErrorKind::UnsupportedInput,
    };
    ProviderError::new(kind, e.to_string())
}

/// One media input to upload before the job is submitted.
pub(super) struct Upload {
    pub node: String,
    pub input: String,
    pub mime: &'static str,
    pub file_name: String,
    pub bytes: Arc<[u8]>,
}

/// A checked workflow and the inputs still to upload into it.
pub(super) struct Prepared {
    pub workflow: ApiWorkflow,
    pub uploads: Vec<Upload>,
}

/// Parses the job's workflow, applies its `values`, checks that every media input targets a file
/// input, and checks the result against the cloud's catalog. Sends nothing.
pub(super) fn prepare(job: &ProviderJob, catalog: &NodeCatalog, limits: Limits) -> Result<Prepared, ProviderError> {
    let expanded;
    let job = if template::is_templated(job) {
        expanded = template::expand(job, catalog).map_err(|(error, _)| error)?;
        &expanded
    } else {
        job
    };
    let empty = Map::new();
    let carried;
    let (mut workflow, values) = match (job.params.get("workflow"), template::card_text(job, template::CARD_WORKFLOW)) {
        (Some(raw), None) => {
            if template::card_text(job, template::CARD_VALUES).is_some() || template::card_text(job, template::CARD_OUTPUTS).is_some() {
                return Err(invalid("the job mixes a workflow card's inputs into another workflow"));
            }
            let bytes = serde_json::to_vec(raw).map_err(|_| invalid("the Comfy Cloud workflow cannot be encoded"))?;
            (ApiWorkflow::parse(&bytes, Some(catalog)).map_err(comfy_error)?, job.params.get("values").and_then(Value::as_object).unwrap_or(&empty))
        }
        (None, Some(text)) => {
            if text.len() > MAX_CARD_TEXT_BYTES || job.params.contains_key("values") {
                return Err(invalid("a Comfy Cloud workflow card has oversized or conflicting inputs"));
            }
            carried = card_values(job)?;
            let mut workflow = ApiWorkflow::parse(text.as_bytes(), Some(catalog)).map_err(comfy_error)?;
            keep_card_outputs(&mut workflow, job, catalog)?;
            (workflow, &carried)
        }
        (Some(_), Some(_)) => return Err(invalid("the job carries two ComfyUI workflows")),
        (None, None) => return Err(invalid("the job has no ComfyUI workflow")),
    };
    let values = values.iter().map(|(target, value)| split_target(target).map(|(node, input)| (node, input, value.clone())));
    workflow.set_inputs(catalog, values.collect::<Result<Vec<_>, _>>()?).map_err(comfy_error)?;
    // Partner nodes bill credits no quote here covers; refused before anything is uploaded or run.
    for (id, node) in &workflow.nodes {
        if catalog.get(&node.class_type).is_some_and(|info| info.api_node) {
            return Err(invalid(format!(
                "node {id} ({}) is a partner node, which Comfy Cloud bills separately; NodeCraft can't price it, so run that model through its own provider",
                node.class_type
            )));
        }
    }
    let mut uploads = Vec::new();
    for input in &job.inputs {
        let JobInput::Media { role, bytes, .. } = input else { continue };
        let (node, name) = split_target(role)?;
        let found = workflow.nodes.get(node).ok_or_else(|| invalid(format!("no node {node} in the workflow")))?;
        let loader = catalog.get(&found.class_type).and_then(|i| i.active_input(&found.inputs, name)).and_then(|spec| match spec.kind {
            InputKind::Combo { upload, .. } => upload,
            _ => None,
        });
        let Some(loader) = loader else {
            return Err(invalid(format!("{node}.{name} is not a file input")));
        };
        if bytes.len() > limits.input_bytes {
            return Err(invalid(format!("{node}.{name} is larger than Comfy Cloud's {} MiB upload limit", limits.input_bytes / MIB)));
        }
        let checked = crate::check_media(bytes, None).map_err(|e| ProviderError::new(ErrorKind::UnsupportedInput, e.message))?;
        crate::comfyui::upload::check_kind(&format!("{node}.{name}"), loader, bytes, checked.mime).map_err(invalid)?;
        if nodecraft_media::is_undecoded_image(checked.mime) {
            return Err(invalid(format!("can't upload {node}.{name}: NodeCraft can't read {} files yet; convert the input to PNG or JPEG", checked.mime)));
        }
        let ext = extension(checked.mime);
        uploads.push(Upload {
            node: node.to_owned(),
            input: name.to_owned(),
            mime: checked.mime,
            file_name: format!("nodecraft-{}.{ext}", checked.hash.to_hex()),
            bytes: Arc::clone(bytes),
        });
    }
    workflow.check(catalog).into_result().map_err(comfy_error)?;
    Ok(Prepared { workflow, uploads })
}

pub(super) use crate::comfyui::upload::extension;

impl Prepared {
    /// Points the upload's input at the stored asset. Comfy Cloud reads `core/ASSET` references
    /// in place of a file name, so this skips the catalog's combo check on purpose.
    pub(super) fn set_asset(&mut self, upload: &Upload, asset: &str) -> Result<(), ProviderError> {
        let node = self.workflow.nodes.get_mut(&upload.node).ok_or_else(|| invalid(format!("no node {} in the workflow", upload.node)))?;
        let reference = serde_json::json!({"__type": "core/ASSET", "info": {"id": asset, "file_path": upload.file_name}});
        node.inputs.insert(upload.input.clone(), InputValue::Value(reference));
        Ok(())
    }

    /// The `POST /api/v2/jobs` body. No `extra_data`: see the module docs on partner nodes.
    pub(super) fn body(&self) -> Result<Value, ProviderError> {
        Ok(serde_json::json!({"workflow": self.workflow.to_json().map_err(comfy_error)?}))
    }
}
