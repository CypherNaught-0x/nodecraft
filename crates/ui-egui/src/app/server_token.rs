//! The question the desktop's ComfyUI panel and the browser's Providers panel both ask before a
//! token goes over plain HTTP.
use crate::controls;
use crate::feedback::{Tone, remark};
use crate::theme::Tokens;
use nodecraft_engine::comfy_workflow_cmds;

/// Says so when the token for `url` would cross the network unencrypted, with the choice to send
/// it anyway.
pub(super) fn insecure_token(ui: &mut egui::Ui, t: &Tokens, url: &str, allow: &mut bool) {
    if !comfy_workflow_cmds::token_in_clear(url) {
        return;
    }
    remark(ui, t, Tone::Warning, "This address isn't encrypted, and isn't a private IP address. A token would be readable on the network.");
    controls::checkbox(ui, t, "Send the token anyway", allow).on_hover_text("Without this, NodeCraft doesn't use this server while it has a token in API keys");
}
