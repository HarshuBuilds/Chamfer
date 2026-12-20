# Color grading depth (M6-04)

## Grading effects

Resolved in `chamfer-compositor::effects` and implemented in both the CPU
reference and the wgpu (WGSL) compositor:

| Kind | Params | Notes |
|---|---|---|
| `hue_saturation` | `hue` (-180..180 deg), `saturation` (0..4) | RGB hue rotation matrix + luma mix. |
| `color_wheels` | `lift`, `gamma`, `gain` — each `[r,g,b]` or `"r,g,b"` | Lift in shadows, gamma 0.1..4, gain multiplicative. |
| `rgb_curves` | `r`, `g`, `b` — arrays of control points or evenly spaced values | Baked at parse time to a 16^3 LUT used by both preview and export. |
| `tint` | `color` (hex) or `r`/`g`/`b`, `amount` (0..1) | Sample plugin effect. |

Because `rgb_curves` resolves to `ResolvedEffect::Lut3D`, preview frames and
export frames run the same LUT path.

## Scopes

`chamfer_compositor::scopes::compute_scopes(&FrameImage)` returns:

- `histogram`: 256 bins each for R, G, B, and BT.709 luma.
- `waveform`: 64 columns × 64 luma levels.
- `vectorscope`: 32×32 Cb/Cr bins (neutral pixels at the center).

Tool `scopes_get {"time_ticks"}` renders one frame through the shared renderer
and returns the full scopes plus a summary (`mean_luma`,
`clipped_low_percent`, `clipped_high_percent`). The UI effect list includes the
new grading effects with defaults in `chamfer_ui::editing::default_effect_params`.

## LUT management

Managed LUTs live in `<bundle>/luts/<name>.cube`. Tools:

- `lut_list` — name, path, parsed cube size, bytes.
- `lut_register {"name", "content" | "path"}` — validates `.cube` text through
  `parse_cube` before an atomic write; names allow letters, digits, `-`, `_`,
  `.` only (no path traversal).
- `lut_delete {"name"}` — removes the managed file.

An effect `lut3d` with `lut_name` (and no `cube`/`path`) resolves from the
bundle's managed LUT directory during evaluation (`chamfer_render::eval`), so
the same effect renders in preview and export.

Tests: `cargo test -p chamfer-compositor --test m6_grading` and
`cargo test -p chamfer-agent --test m6_tools lut_management_validates_registers_lists_and_deletes`.
