# `shortform`

Assemble a captioned vertical short from one video asset, a music track, and a
transcript/brief, then optionally queue render variants.

## Options

| Option | Default | Meaning |
|---|---|---|
| `asset_id` / `video_asset_id` | first video asset | Source video |
| `music_asset_id` / `music_asset` | first audio asset | Music bed |
| `duration` / `max_duration` | `60s` | Cut length (clamped to asset) |
| `source_start` | `0` | Source offset |
| `voice` | `true` | Add the video's audio to the first audio track |
| `duck_db` | `-12` | Music ducking reduction while voice is above threshold |
| `threshold_db` | `-30` | Sidechain threshold |
| `attack_ms` / `release_ms` | `40` / `250` | Ducking envelope |
| `fade_ms` | `300` | Music fade in/out |
| `vertical` | `true` | Install 9:16 cover transform |
| `focus_x` / `focus_y` | `0.5` | Reframe focus |
| `captions` | `true` | Add captions from stored transcript/brief |
| `style` | `clean` | Caption preset (`clean`, `bold`, `outline`, `shadow`, `karaoke`) |
| `words_per_caption` | `5` | Words per caption cue |
| `output` | none | Main render path; required to queue a render |
| `variants` | `true` | Queue `render_variants` when `output` is set |
| `variant_presets` | `["16:9", "1:1", "4:5"]` | Variant presets for auto-queued variants |
| `scale`, `crf`, `preset`, `chunk_frames` | - | Passed to render/variants |
| `target_lufs` / `true_peak_db` | `-14` / `-1` | Loudness normalization |

## What it does

1. Adds a V1 clip for the asset (keeps an existing clip with a warning).
2. Adds the voice clip on A1 if empty.
3. Adds an A2 music track when needed (`Op::AddTrack`), a music clip, an
   `audio.duck` effect, and `audio.fades`.
4. Adds a cover `transform` effect to the video clip.
5. Generates captions from the stored transcript; if absent, uses `text`,
   `transcript_text`, or `brief` via the timed-word fallback.
6. When `output` is set, queues the main render with `target_lufs` (-14) and
   `true_peak_db` (-1), then queues one variant job per preset (when
   `variants` is true).

## Example

```json
{
  "recipe": "shortform",
  "options": {
    "asset_id": "asset-1",
    "music_asset_id": "asset-4",
    "duration": 60,
    "output": "out/shortform-vertical.mp4",
    "variants": true,
    "style": "karaoke",
    "focus_x": 0.55
  }
}
```

## Notes

- The transcript is read from the index; run `analysis_start` with `text` or a
  whisper model first for best caption timing.
- Subject hints are stored separately; use `vertical-reframe` for keyframed
  panning based on hints.
- `audio.duck` needs the voice and music on separate audio tracks; the recipe
  adds the second track automatically.
