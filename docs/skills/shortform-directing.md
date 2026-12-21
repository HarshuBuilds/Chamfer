# Short-form directing (layered-paper pilot)

This skill doc covers the creator-workflow directing path: pacing cut with a
receipt, the single built-in motion style, and the cover still. Every step is
a deterministic recipe or typed op on the shared op bus, so preview, export,
undo, and receipts behave like manual edits. No Node, Electron, Chromium,
Remotion, or Three.js runtime is used (ADR-027).

## 1. Tighten pacing and record the cut

Start analysis, then run `filler-cut` with a named pacing profile:

```json
{ "recipe": "filler-cut", "options": { "pacing_profile": "natural", "analysis_kind": "transcript" } }
```

- Profiles: `tight` (pause over 180 ms shortened to 60 ms), `natural` (300 ms
  to 140 ms), `conversational` (450 ms to 220 ms).
- Detection (`chamfer_index::pacing`) finds filler words, stutters (same word
  repeated within 350 ms), retakes (a 1-4 word phrase repeated immediately;
  the second take is kept), false starts (a restart cue before a 400 ms or
  longer pause), and long pauses. Pause cuts are limited to quiet ranges when
  a vocal-energy check is supplied.
- Result: `artifacts/cut-receipt-<revision>.json` (schema
  `chamfer.cut_receipt.v0`) with the profile, duration, kept/removed ticks,
  and sorted removed ranges with reasons. The receipt path is returned as
  `cut_receipt_path`.
- The same plan is deterministic for the same transcript, profile, and energy
  samples; no wall-clock time is read.

CLI: `chamfer --json recipe run Show.chamfer filler-cut --options-file cut.json`

## 2. Apply the moving look

The `directing` recipe applies the original 2.5D style `layered-paper` to
every unlocked video clip. It accepts any mix of these options:

| Option | Values |
|---|---|
| `camera` | `push-in`, `pull-out`, `pan-left`, `tilt-up` |
| `mood` | `warm-afternoon`, `cool-evening`, `soft-studio` |
| `text` / `title` | caption text placed on the first unlocked video clip |
| `text_preset` | `title-card`, `lower-third`, `caption-badge` (default `lower-third`) |

```json
{
  "recipe": "directing",
  "options": {
    "camera": "push-in",
    "mood": "warm-afternoon",
    "text": "Three ways to cut faster",
    "text_preset": "title-card"
  }
}
```

What the presets create (all ordinary ops, so `undo` reverts the whole batch):

- **Camera**: a `transform` effect plus linear keyframes over the clip
  (`scale` 1.0 -> 1.12 for push-in, the reverse for pull-out; `translate_x`
  or `translate_y` +24 -> -24 px with `scale` 1.06 for pan-left and tilt-up).
- **Mood**: `brightness_contrast_saturation` and `tint` effects. Warm uses a
  soft `#ffb46b` tint, cool uses `#6b8cff`, studio lifts brightness slightly.
- **Text**: caption style params (`preset`, `font_size_fraction`, `color`,
  `outline_width`, `highlight_bg`, `position`, ...) using the existing text
  renderer presets `clean`, `bold`, `outline`, `shadow`, `karaoke`.

If the project has a brand kit (`set_brand_kit`), its `caption_style` preset
name and recognised style keys in `params` (for example `color`,
`outline_color`, `highlight_bg`) override the preset style for captions the
recipe creates.

Clips with `regen_locked: true` are skipped and reported in `warnings`. List
available presets with the `capabilities` tool under `"directing"`.

Preview and GPU/CPU output come from the same evaluator; golden and
preview/export tests live in
`crates/chamfer-agent/tests/directing_render.rs` and the golden frame is
`tests/golden/directing/layered_paper_capture.png`.

## 3. Export a cover still

```json
{
  "recipe": "cover",
  "options": {
    "time": "0.5s",
    "text": "Watch this first",
    "text_preset": "title-card",
    "output": "C:/work/out/cover.png"
  }
}
```

- `time` / `time_ticks` chooses the frame; the default is the sequence middle.
- `text` is optional; when present it adds one caption starting at the chosen
  time (up to 1 s or the end of the sequence) with the chosen `text_preset`
  (default `title-card`).
- `width` and `height` optionally override the still size.
- The result includes `cover_still` (the `render_frame` result with `path`,
  `digest`, and `key`) and `cover_output_path` when `output` is set. The still
  is the same cached PNG that `render_frame` returns for that revision and
  time, so repeated runs give the same digest.

CLI: `chamfer --json recipe run Show.chamfer cover --options-file cover.json`

## 4. Keep approved clips safe

Lock a clip after you approve its look so recipes skip it:

```json
{
  "base_revision": 12,
  "ops": [{ "type": "set_clip_regen_lock", "clip_id": "clip-3", "locked": true }],
  "intent": "lock approved clip"
}
```

Read locked clips and the current brief with the `project_inspect` tool. See
[review-workflow.md](review-workflow.md) for notes, rules, and references.

## Limits

- One style only: four camera moves, three moods, three text presets. More
  presets or scene/character systems need a new ADR and pilot evidence.
- The `cover` recipe writes PNG through the existing frame renderer; it does
  not add JPEG or platform-specific cover formats.
- Presets are fixed constants in code. Changing them changes golden frames and
  cut receipts, so treat them as versioned behaviour.
