# ComfyUI example workflows

Five small workflows for trying the **ComfyUI workflow** card. They need a recent ComfyUI (tested
with 0.49.3) and its built-in nodes only: no model files, and each finishes in about a second.

| File | Format | Shows |
|---|---|---|
| `resize-photo.api.json` | API | A photo wired into the card, enlarged by `resize_type.multiplier` |
| `three-images.api.json` | API | A growing input (`images.image0` … `images.image2`) and three results |
| `noise-variations.ui.json` | UI | A seed set to **Randomise**, so each run differs, and a resize to an exact size |
| `soft-negative.ui.json` | UI | A subgraph with another inside it, placed twice with its own values and once bypassed |
| `noise-clip.ui.json` | UI | A seed set to **Add 1**, and a video result |

Check your server in the **ComfyUI** panel, then drop a file on the canvas. Or use the command line
with a ComfyUI server from your settings:

```sh
nodecraft-cli comfy import examples/comfyui/noise-variations.ui.json --out noise.ncraft
```

To import and run them against your own server, through the engine and then the command line:

```sh
NODECRAFT_LIVE_COMFYUI=1 cargo test -p nodecraft-engine --test it comfy_examples
NODECRAFT_LIVE_COMFYUI=1 cargo test -p nodecraft-cli live_comfyui
```
