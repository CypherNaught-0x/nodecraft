## 2026-12-18 · Card controls take clicks only at editing zoom (#1114)

A card's controls live in world space, so they shrink with the canvas. A control row is
`body_size + control_gap` (19) world points tall. At the 55% zoom where the body still shows, that
is about 10 points on screen, well under the 24-point minimum of WCAG 2.5.8.

The issue offered two fixes. The first was to keep a minimum screen-space hit rect for each
control. egui's built-in widgets (sliders, drag values, combo boxes, text fields) hit-test their
own layout rect, so a larger hit area would mean growing their layout with the zoom, which changes
card heights as you zoom, or forking every widget. The second, which we took, was to stop
accepting clicks below a threshold.

Below `card::edit_min_zoom` (where a row is under `control_min_screen`, 16 screen points, about
84%):

- **Look:** the body's controls are drawn the same, with `disabled_alpha` 1.
- **Input:** they are disabled, so they take no new clicks, drags or keyboard focus. A click or drag
  falls through to the card (select, move), and the wheel pans the canvas rather than scrolling
  the body.
- **Hint:** hovering the controls (not a preview above them) says "Zoom in to edit, or use the
  inspector".
- **In flight:** a drag already under way when the zoom crosses the threshold (a slider, an audio
  scrubber) keeps its control until it ends, so it still commits. A text field that already had
  focus keeps it, and so its draft, until the next click elsewhere blurs and commits it.

The title, ports and output handle are not affected; they have their own screen-size minimums.

The inspector edits the same parameters at full size at any zoom. It is the equivalent control
that WCAG 2.5.8 allows, and the route for keyboard users.

The cost is that a "fit all" over a large board leaves the cards read-only until you zoom in.
Tests that edit cards now zoom to at least 90% first. The threshold is one token
(`control_min_screen`), so it can be tuned without touching code.
