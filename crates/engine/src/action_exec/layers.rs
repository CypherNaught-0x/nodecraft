//! The Layer Editor's executor (#101): decodes the connected images, matches each stored layer
//! to its image, and composites them into one PNG with the fonts the node holds (#548).
use super::storage::Unread;
use super::{LocalActions, Step, flag, whole, word};
use nodecraft_actions::image::ImageLimits;
use nodecraft_actions::layers::{self, Frame, Layers};
use nodecraft_types::{ParamValues, Value};

/// The frame a Layer Editor node's parameters describe.
pub(crate) fn frame(params: &ParamValues) -> Result<Frame, String> {
    let edge = |name| {
        whole(params, name).and_then(|v| {
            u32::try_from(v).ok().filter(|v| (layers::MIN_FRAME..=layers::MAX_FRAME).contains(v)).ok_or(format!("the {name} is 100 to 4096 pixels"))
        })
    };
    let background =
        if flag(params, "transparent")? { [0, 0, 0, 0] } else { layers::parse_color(word(params, "background")?).map_err(|_| "the background is #rrggbb")? };
    Ok(Frame { width: edge("width")?, height: edge("height")?, background })
}

/// Each input's origin node, as planned (empty where it isn't known).
pub(crate) fn sources(params: &ParamValues) -> Vec<String> {
    match params.get(nodecraft_nodes::layers::SOURCES_PARAM) {
        Some(Value::List(items)) => items.iter().map(|v| if let Value::Text(t) = v { t.clone() } else { String::new() }).collect(),
        _ => Vec::new(),
    }
}

/// The fonts `held` draws with, and this computer's for what they and Lato lack.
pub(crate) fn drawable(held: &[(String, Vec<u8>)]) -> layers::Fonts<'_> {
    let mut fonts = layers::Fonts::default().with_fallback(crate::text_fonts::fallback());
    for (name, bytes) in held {
        // A font that can't be read draws as Lato, as a missing one does.
        let _ = fonts.add(name, bytes);
    }
    fonts
}

impl LocalActions {
    /// The bytes of each font the node holds, by name. A font that isn't there, or isn't one, is
    /// left out; one that can't be read yet ends the step, which would draw in another otherwise.
    pub(super) fn fonts(&self, params: &ParamValues, step: &Step<'_>) -> Result<Vec<(String, Vec<u8>)>, String> {
        let Some(Value::List(fonts)) = params.get(nodecraft_nodes::layers::FONTS_PARAM) else { return Ok(Vec::new()) };
        let mut held = Vec::new();
        for font in fonts.iter().take(layers::MAX_FONTS) {
            let Value::List(pair) = font else { continue };
            let (Some(Value::Text(name)), Some(Value::Media(asset))) = (pair.first(), pair.get(1)) else { continue };
            // A font larger than any font may be is left out before any of it is read.
            if self.stored_len(asset).is_none_or(|bytes| bytes > layers::MAX_FONT_BYTES as u64) {
                continue;
            }
            match self.input_bytes(asset, step) {
                Ok(bytes) if bytes.len() <= layers::MAX_FONT_BYTES => held.push((name.clone(), bytes)),
                Ok(_) | Err(Unread::Input(_)) => {}
                Err(Unread::Step(reason)) => return Err(reason),
            }
        }
        Ok(held)
    }

    /// How large an asset is, without reading it; None when it isn't in this project.
    fn stored_len(&self, asset: &nodecraft_types::AssetRef) -> Option<u64> {
        if let Some(resident) = self.assets.get(&asset.hash) {
            return u64::try_from(resident.len()).ok();
        }
        self.assets.preview_read(asset).ok().map(|read| read.byte_len())
    }

    pub(super) fn layers(&self, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        let json = match params.get(nodecraft_nodes::layers::SPEC_PARAM) {
            None => nodecraft_nodes::layers::EMPTY,
            Some(Value::Text(json)) => json,
            Some(_) => return Err("the layers can't be read".into()),
        };
        let stored = Layers::parse(json).map_err(|e| format!("the layers can't be read: {e}"))?;
        let frame = frame(params)?;
        let mut sources = sources(params);
        sources.resize(inputs.len(), String::new());
        let resolved = stored.resolve(&sources, frame).map_err(|e| format!("the layers can't be drawn: {e}"))?;
        // Read only what a visible layer shows, and stop before the images alone are over the
        // working budget the compositor would refuse anyway.
        let limits = ImageLimits::default();
        let (mut read, mut decoded) = (0u64, 0u64);
        let mut files = Vec::new();
        for (value, shown) in inputs.iter().zip(resolved.shown(inputs.len())) {
            files.push(if shown {
                let file = self.encoded(Some(value), false, limits, step)?;
                read = read.saturating_add(file.bytes.len() as u64);
                decoded = decoded.saturating_add(file.pixels.saturating_mul(4));
                if read.max(decoded) > limits.working_bytes {
                    return Err("the connected images are too large to draw together; make some smaller first (Resize)".into());
                }
                Some(file)
            } else {
                None
            });
        }
        let bytes = self.fonts(params, step)?;
        let _turn = self.turn(step)?;
        let mut images = Vec::with_capacity(files.len());
        for file in files {
            images.push(file.map(|file| self.decode(file, None, limits)).transpose()?.map(|(image, _)| image));
        }
        let fonts = drawable(&bytes);
        let out = layers::composite_controlled(frame, &resolved, &images, &fonts, 1.0, limits, self.work_check().as_ref())
            .map_err(|e| self.control_error(format!("image.layers failed: {e}")))?;
        self.stage(&out)
    }
}
