## 2026-12-22 · A drag preview scales the settings counted in pixels

A drag preview works on copies of at most 512 pixels, but passed Blur's strength and Expand
canvas's margins on as they were. On a 3,000-pixel photo the preview's blur looked six times
stronger than the result, and Expand's margins six times wider.

- **An image carries how much smaller than full size it is.** `LocalActions` works it out when it
  scales an input down and hands it on to what an action makes of it, so a blur after a crop after
  an expand still knows. It is kept beside the run's staged images, never recorded.
- **Settings counted in pixels are multiplied by it**: `image.blur` strength (one that ends up
  below the smallest the actions accept is no blur) and `image.expand` margins (rounded). The
  other built-in settings are fractions, angles or factors and need nothing. A new action with a
  setting in pixels scales it the same way, through `LocalActions::raster_scaled`.
- **Custom shaders are passed their settings unchanged.** The app can't know which of them count
  pixels, so a shader that uses `texel` offsets may still look stronger while its slider moves.

Replaces the part of [2026-10-22 · Drag previews are view state, made
small](2026-10-22-drag-previews.md) that let such previews look stronger than the result.
