# Keyframe curves and effect updates (M6-03)

## Ops

- `update_keyframe` updates `value`, `time`, `interpolation`
  (`linear` | `hold` | `ease` | `bezier`), and optional bezier handles
  `[x1, y1, x2, y2]` in one atomic op. Time is clip-local and validated
  against the clip duration.
- `update_effect` updates an effect's `enabled` flag and/or merges `params`
  without a remove+add pair.

Both ops are permission-classified as non-destructive edits and invert for
undo.

## Tools

- `keyframe_curve_get {"clip_id", "property"?, "samples"?}` returns keyframes
  and sampled curve points from `chamfer_render::curve::sample_curve` plus
  presets (`linear`, `ease`, `ease_in`, `ease_out`, `ease_in_out`). Preview and
  export both call `chamfer_render::eval::sample_keyframes` with the same
  cubic-bezier solver.
- `keyframe_set {"clip_id", "keyframe_id", "value"?, "time_ticks"?, "interpolation"?, "bezier"?}`
  builds one `UpdateKeyframe` op and applies it through the op bus.

## UI

The inspector **Keyframes** tab lists keyframes; click one to select it. The
curve editor shows interpolation, time, value, and four bezier handle values
when interpolation is `bezier`, then submits `UpdateKeyframe` via
`ChamferApp::update_keyframe` (`chamfer_ui::editing::update_keyframe_ops`).
Each animated property lane draws the sampled curve and keyframe dots.

## New effects and transitions

- `hue_saturation` (`hue` degrees -180..180, `saturation` 0..4)
- `color_wheels` (`lift`, `gamma`, `gain` each as RGB array or `"r,g,b"`)
- `rgb_curves` (`r`, `g`, `b` curves baked to a 16^3 LUT)
- `tint` (`color` hex or `r`/`g`/`b`, `amount`) — registered by the sample plugin
- transition `push` (alias of `slide`)

CPU and GPU paths implement the same formulas; preview and export share the
evaluator.

Tests: `cargo test -p chamfer-compositor --test m6_grading` and
`cargo test -p chamfer-agent --test m6_tools keyframe_curve_get_and_keyframe_set_drive_bezier_curves`.
