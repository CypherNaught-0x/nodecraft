//! Converting a video NodeCraft can't edit as it is (HEVC, AV1, ProRes, 10-bit or HDR, interlaced…)
//! into one it can: a WebM (VP9 and Opus) in BT.709, which is what every other video action makes.
//! It runs on the host's video service; the source is never changed, and the wire from it says what the
//! converted video was made from.
use crate::action::{ActionKind, choice, kind, port};
use nodecraft_types::Modality;

pub const ID: &str = "video.convert";

/// The one kind here.
pub fn video_kind() -> ActionKind {
    // Everything else is made from this one, so it starts out at the best quality.
    let quality = choice("quality", "Quality", &[("draft", "Draft (smallest file)"), ("standard", "Standard"), ("high", "High (largest file)")], "high");
    let (from, to) = (port("video", Modality::Video, false), port("out", Modality::Video, false));
    kind(ID, "Convert for editing", vec![from], vec![to], vec![quality])
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_types::Value;

    #[test]
    fn it_takes_a_video_and_makes_one_at_high_quality() {
        let registry = crate::Registry::builtins().unwrap();
        let kind = registry.get(ID).unwrap();
        let node = kind.instantiate_instance(nodecraft_types::NodeId::from_bytes([7; 16]), Default::default(), &Default::default()).unwrap();
        assert_eq!(node.params.get("quality"), Some(&Value::Text("high".into())));
        assert_eq!((node.inputs[0].port_type.modality, node.outputs[0].port_type.modality), (Modality::Video, Modality::Video));
    }
}
