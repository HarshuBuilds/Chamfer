# `vertical-reframe`

Install a cover crop for the current sequence resolution, with optional
keyframed panning based on manual keyframes or stored subject hints.

## Options

| Option | Default | Meaning |
|---|---|---|
| `focus_x` / `focus_y` | `0.5` | Base focus in `[0, 1]` |
| `scale` | auto | Explicit cover scale (must still cover the frame) |
| `keyframes` | none | Array of `{time_ticks or time, focus_x, focus_y}` |
| `subjects` | none | Inline subject hints `{start_ticks, end_ticks, focus_x, focus_y}` |

If no keyframes or inline subjects are given, the recipe reads stored
`subjects` analysis for the clip's asset from the index.

## Transform math

- `scale = max(target_w / src_w, target_h / src_h)` (or explicit `scale`).
- Visible width = `min(target_w / (src_w * scale), 1)`; focus is clamped so the
  scaled image always covers the frame (no black edges).
- `translate_x = (0.5 - focus_x) * src_w * scale`,
  `translate_y = (0.5 - focus_y) * src_h * scale`.

## Ops

- Adds a `transform` effect with `scale`, `translate_x`, `translate_y`.
- For each hint/keyframe, adds keyframes on `transform.translate_x` and
  `transform.translate_y` at clip-relative ticks.

## Notes

- Source dimensions come from the asset metadata (fallback 1920x1080).
- Check caption placement with the UI safe-area overlay.
- One undo reverts the whole reframe batch (effect + keyframes).
