//! Partner (paid API) nodes on a ComfyUI server that isn't Comfy Cloud. They run on the model
//! makers' own services and spend the credits of a Comfy account, whose key travels in the
//! `extra_data` of the prompt that needs it. The person turns this on for each server, because
//! whoever runs the server can read the key.
//!
//! The key goes only with a workflow that holds a partner node, only in a run whose quote said it
//! costs money, and never to another address the server redirects to. A failed or lost partner
//! run is never sent again by itself: its nodes may have spent credits already.
use nodecraft_comfy::{ApiWorkflow, NodeCatalog};
use serde_json::{Value, json};

use crate::secrets::Secret;
use crate::{ErrorKind, ProviderError};

/// The `extra_data` entry ComfyUI reads the Comfy account key from.
pub(super) const KEY_FIELD: &str = "api_key_comfy_org";
/// Marks the handle of a prompt that may have spent credits.
const MARK: &str = "comfy_partner_v1";
const REDACTED: &str = "[key]";

/// Whether a server gets the person's Comfy key for its partner nodes.
#[derive(Clone, Debug, Default)]
pub enum PartnerNodes {
    /// Not turned on for this server: a workflow is sent as it is, and the server refuses its
    /// partner nodes unless it has a key of its own.
    #[default]
    Off,
    /// Turned on, with the key.
    Key(Secret),
    /// Turned on, but it can't be used; why, and what to do about it.
    Unavailable(String),
}

/// The first partner node of `workflow`, as "node 3 (Class)".
pub(super) fn first(workflow: &ApiWorkflow, catalog: &NodeCatalog) -> Option<String> {
    let paid = |class: &str| catalog.get(class).is_some_and(|info| info.api_node);
    workflow.nodes.iter().find(|(_, node)| paid(&node.class_type)).map(|(id, node)| {
        let short = |text: &str| text.chars().filter(|c| !c.is_control()).take(64).collect::<String>();
        format!("node {} ({})", short(id), short(&node.class_type))
    })
}

impl PartnerNodes {
    pub(super) fn key(&self) -> Option<&Secret> {
        match self {
            Self::Key(key) => Some(key),
            Self::Off | Self::Unavailable(_) => None,
        }
    }

    /// Refuses a workflow whose partner nodes can't be paid for here, or when the person wasn't
    /// told that the run costs money (`charged`). Asked before anything is uploaded.
    pub(super) fn check(&self, workflow: &ApiWorkflow, catalog: &NodeCatalog, charged: bool) -> Result<(), ProviderError> {
        if matches!(self, Self::Off) {
            return Ok(());
        }
        let Some(node) = first(workflow, catalog) else { return Ok(()) };
        let refused = |why: &str| Err(ProviderError::new(ErrorKind::UnsupportedInput, format!("{node} is a paid partner node, but {why}")));
        match self {
            Self::Unavailable(why) => refused(why),
            _ if !charged => refused(
                "this run was quoted as free, so nothing was sent. Check the server in the ComfyUI servers panel, or import the workflow again, and the next quote will show it",
            ),
            _ => Ok(()),
        }
    }

    /// `error` without the key, should the server have repeated it.
    pub(super) fn scrub(&self, mut error: ProviderError) -> ProviderError {
        if let Some(key) = self.key()
            && error.message.contains(key.expose())
        {
            error.message = error.message.replace(key.expose(), REDACTED);
        }
        error
    }

    /// A reply's `body` without the key, so no part of it an error quotes can hold it.
    pub(super) fn scrub_body(&self, body: Vec<u8>) -> Vec<u8> {
        let Some(key) = self.key() else { return body };
        // In JSON the key may be escaped; a Secret holds visible ASCII only.
        let quoted = Value::String(key.expose().to_owned()).to_string();
        let escaped = quoted.trim_matches('"');
        let text = String::from_utf8_lossy(&body);
        let forms = [key.expose().to_owned(), escaped.to_owned(), escaped.replace('/', "\\/")];
        if !forms.iter().any(|form| text.contains(form.as_str())) {
            drop(text);
            return body;
        }
        forms.iter().fold(text.into_owned(), |text, form| text.replace(form.as_str(), REDACTED)).into_bytes()
    }
}

/// `data` saying that its prompt may have spent credits.
pub(super) fn mark(mut data: Value) -> Value {
    if data.is_null() {
        data = json!({});
    }
    if let Some(object) = data.as_object_mut() {
        object.insert(MARK.into(), Value::Bool(true));
    }
    data
}

/// Whether [`mark`] marked `data`.
pub(super) fn marked(data: &Value) -> bool {
    data.get(MARK) == Some(&Value::Bool(true))
}

/// A failure of a prompt that may have spent credits: never one that is run again by itself.
pub(super) fn final_failure(error: ProviderError) -> ProviderError {
    if error.is_transient() {
        ProviderError::new(
            ErrorKind::JobFailed,
            format!("{}. It wasn't run again by itself, because its partner nodes may have spent comfy.org credits", error.message),
        )
    } else {
        error
    }
}

/// A partner workflow whose submit got no usable answer, and that the server doesn't list.
pub(super) fn lost(error: &ProviderError) -> ProviderError {
    ProviderError::new(
        ErrorKind::JobFailed,
        format!(
            "the workflow was sent, but the server's answer was lost ({}). Its partner nodes may still run and spend comfy.org credits: \
             look at the server's queue before you run it again",
            error.message
        ),
    )
}

/// A prompt that may have spent credits and that the server, asked, doesn't have: it was restarted,
/// or the prompt never arrived. Nothing else ends such a prompt as `NotFound`, because that kind has
/// the next run buy it again.
pub(super) fn gone() -> ProviderError {
    ProviderError::new(
        ErrorKind::NotFound,
        "the server doesn't have this prompt (was it restarted?). Its partner nodes may have spent comfy.org credits: \
         check your Comfy account before you run it again",
    )
}

/// `error` from asking where a prompt is that may have spent credits. ComfyUI always answers that with
/// its queue and history, so any other answer, whatever its status, comes from something in front of
/// it (a tunnel whose server is away, a sign-in page) and says no more about the prompt than a lost
/// connection does. Only two kinds stay as they are: a refused token, which the person has to put
/// right, and an answer of ComfyUI's own that is too large to read.
pub(super) fn unheard(error: ProviderError) -> ProviderError {
    if error.is_transient() && error.kind != ErrorKind::Server || matches!(error.kind, ErrorKind::Auth | ErrorKind::TooLarge) {
        return error;
    }
    ProviderError { kind: ErrorKind::Network, message: format!("ComfyUI didn't answer at the server's address ({})", error.message), ..error }
}

/// `error` from fetching what a prompt made that may have spent credits. A file that isn't there now
/// (HTTP 404 or 410), or a page in its place, doesn't mean that the prompt is gone: it is tried a few
/// more times, and the prompt is kept.
pub(super) fn unfetched(error: ProviderError) -> ProviderError {
    if !matches!(error.kind, ErrorKind::NotFound | ErrorKind::Malformed) {
        return error;
    }
    ProviderError { kind: ErrorKind::Server, message: format!("the server didn't hand over a file the workflow saved ({})", error.message), ..error }
}

/// Why a prompt that may have spent credits isn't stopped: it is done, so its result is fetched.
pub(super) fn made() -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, "the workflow had already finished on the server, and its result may have been paid for")
}

/// What to do about a partner node that failed on a server the key isn't sent to.
pub(super) fn hint(error: ProviderError) -> ProviderError {
    if cfg!(target_arch = "wasm32") {
        return error;
    }
    ProviderError::new(
        error.kind,
        format!(
            "{}. This is a paid partner node: to pay with your Comfy key, turn on “Send my Comfy key for partner nodes” for this server in the ComfyUI servers panel",
            error.message.trim_end_matches('.')
        ),
    )
}

#[cfg(test)]
mod tests;
